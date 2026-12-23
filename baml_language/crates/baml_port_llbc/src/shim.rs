//! The Rust half of the boundary: for each bound function, the body of its
//! binding, and for each bound type, the handle that carries it.
//!
//! The bodies call the original items in patched copies of their crates
//! (see `patch.rs`), converting each argument from its binding type and the
//! result back. They are written to `shim.json` at port time, when the LLBC
//! is at hand, and spliced into the starter code `baml check` writes (see
//! `fill.rs`), whose signatures they assume: a `rust class` is an `Arc` of its
//! handle where the signature names it, also in an option or a tuple, and a
//! `RustObject` inside anything else. A `string` parameter is a `&str`, and
//! every other value is owned (see `owned.rs`).

use crate::boundary::{self, Access, Boundary};
use crate::cx::{Adt, Apart, Cx, StdError, StdNumber, Time};
use crate::inst::{FnInst, TypeInst};
use crate::outline::{self, Exit, Outline, Pass};
use crate::owned::TYPES;
use crate::patch::{Krate, Sources};
use crate::visit::VisitOnce;
use anyhow::Result;
use charon_lib::ast::{
    Field, FieldId, FunDecl, FunDeclId, FunSource, GlobalDeclId, GlobalSource, ImplElem, IntegerTy,
    ItemId, PathElem, RefKind, Region, ScalarTy, TraitDeclRef, Ty, TyKind, TypeDbVar, TypeDeclId,
    TypeDeclKind, TypeDeclRef, TypeVarId, Variant, VariantId,
};
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::PathBuf;

/// A generated function that holds the statements of an outline.
#[derive(Serialize, Deserialize, Clone)]
pub(crate) struct Outlined {
    /// The key of the binding that calls it.
    pub key: String,
    /// See `Outline::modules`.
    pub modules: Vec<String>,
    pub item: String,
    /// A function of the module that `item` calls and that may not be
    /// there, as it is written where it is not (see [`Gen::made_test`]).
    pub absent: Option<String>,
}

impl Outlined {
    /// The functions it is written as.
    pub(crate) fn items(&self) -> impl Iterator<Item = &String> {
        std::iter::once(&self.item).chain(&self.absent)
    }

    pub(crate) fn items_mut(&mut self) -> impl Iterator<Item = &mut String> {
        std::iter::once(&mut self.item).chain(&mut self.absent)
    }
}

/// What `fill` needs to turn the starter code into a working crate.
#[derive(Serialize, Deserialize, Default)]
pub(crate) struct Spec {
    /// Handle definitions, keyed by module path (`a::b::Name`).
    pub types: BTreeMap<String, String>,
    /// Binding bodies, keyed by namespace and name (`a.b.f`). A body refers
    /// to the binding's parameters as `__p0`, `__p1`, ...
    pub functions: BTreeMap<String, String>,
    /// The functions that convert between plain types and their bindings.
    pub conversions: Vec<String>,
    /// The outlines to add to each patched file, by its path relative to
    /// the port's output directory.
    pub outlines: BTreeMap<std::path::PathBuf, Vec<Outlined>>,
    /// The patched crates the bodies call into.
    pub crates: Vec<Krate>,
    /// A lock file for the port to start from, relative to the
    /// port's output directory.
    pub lock: Option<std::path::PathBuf>,
}

/// The binding key of a namespace member: `a.b.name`.
pub(crate) fn key(ns: &[String], name: &str) -> String {
    ns.iter()
        .map(String::as_str)
        .chain([name])
        .map(baml_codegen::escape)
        .collect::<Vec<_>>()
        .join(".")
}

/// What the shim could call and make were some types the handles, asked
/// while a boundary is sought. It has a context of its own, where those
/// types are the handles. Nothing is written, so it names a handle for its
/// type alone and an outline for nothing, as no name tells what can be made.
pub(crate) struct Trial<'c, 'a> {
    cx: Cx<'a>,
    sources: &'c Sources,
    outliner: &'c outline::Outliner<'c, 'a>,
    /// The handles of `cx`.
    held: RefCell<Option<Vec<TypeInst>>>,
    known: Known,
}

/// What a generator found that holds whatever the handles are.
#[derive(Default)]
struct Known {
    /// What [`Gen::available`] gives.
    available: RefCell<FxHashMap<ItemId, bool>>,
    /// What [`Gen::ty`] gives.
    types: RefCell<FxHashMap<Ty, Result<String, String>>>,
}

impl<'c, 'a> Trial<'c, 'a> {
    pub(crate) fn new(
        cx: Cx<'a>,
        sources: &'c Sources,
        outliner: &'c outline::Outliner<'c, 'a>,
    ) -> Self {
        Trial {
            cx,
            sources,
            outliner,
            held: RefCell::default(),
            known: Known::default(),
        }
    }

    fn generator<'s>(
        &'s self,
        handles: &BTreeMap<TypeInst, Vec<boundary::Blocker>>,
        by_value: &'s BTreeSet<TypeDeclId>,
    ) -> Gen<'s, 'a> {
        let mut held = self.held.borrow_mut();
        if !held.as_ref().is_some_and(|h| h.iter().eq(handles.keys())) {
            let named = |t: &TypeInst| (t.clone(), self.cx.short(t.id));
            self.cx
                .rust_types
                .replace(handles.keys().map(named).collect());
            self.forget_held();
            *held = Some(handles.keys().cloned().collect());
        }
        Gen::new(&self.cx, self.sources, self.outliner, by_value, &self.known)
    }

    /// Why no binding can call the use `f` while `handles` are the handles
    /// and `by_value` cross by value, when none can.
    pub(crate) fn uncallable(
        &self,
        handles: &BTreeMap<TypeInst, Vec<boundary::Blocker>>,
        by_value: &BTreeSet<TypeDeclId>,
        f: &FnInst,
    ) -> Option<String> {
        let g = self.generator(handles, by_value);
        // Only tests call test-only code, and the native build has none.
        if g.test_only(f.id) {
            return None;
        }
        g.binding(&self.cx.k.fun_decls[f.id], f, "").err()
    }

    /// Forgets what the context found that depends on which types are
    /// handles, which changed.
    fn forget_held(&self) {
        self.cx.in_out.borrow_mut().clear();
        self.cx.shares.borrow_mut().clear();
    }

    /// Why no function can be made of the outline `o` of `f`, when none
    /// can.
    pub(crate) fn unoutlinable(
        &self,
        handles: &BTreeMap<TypeInst, Vec<boundary::Blocker>>,
        by_value: &BTreeSet<TypeDeclId>,
        f: FunDeclId,
        o: &Outline,
    ) -> Option<String> {
        self.generator(handles, by_value)
            .outline(f, "__outline", o)
            .err()
    }
}

/// The shim of the bindings in `written`, which has the key of every item the
/// port has.
pub(crate) fn spec(
    cx: &Cx,
    boundary: &Boundary,
    sources: &Sources,
    outlines: &outline::Memo,
    written: &BTreeSet<String>,
) -> Spec {
    let mut spec = Spec {
        crates: sources.crates.values().cloned().collect(),
        lock: sources.lock.clone(),
        ..Spec::default()
    };
    let outliner = outline::Outliner::new(cx, sources, outlines);
    let known = Known::default();
    let g = Gen::new(cx, sources, &outliner, &boundary.by_value, &known);
    for t in boundary.bound_types.keys() {
        let ns = cx.ns_of(t.id);
        let name = cx.rust_types.borrow()[t].clone();
        // No value of a whole parameterized type, or of one a handle can't
        // hold, crosses (see `Boundary`), so its handle only names it.
        let generics = &cx.k.type_decls[t.id].generics;
        let opaque = (t.is_whole()
            && (!generics.types.is_empty() || !generics.const_generics.is_empty()))
            || !generics.regions.is_empty()
            || cx.handle_blocker(t).is_some();
        let inner = g
            .type_path(t)
            .ok()
            .filter(|_| g.available(t.id) && !opaque)
            .unwrap_or_else(|| "::core::convert::Infallible".into());
        let inner = if cx.conventions.static_refs.contains(&t.id) {
            format!("&'static {inner}")
        } else {
            inner
        };
        let type_key = ns
            .iter()
            .chain([&name])
            .map(|s| baml_codegen::escape(s))
            .collect::<Vec<_>>()
            .join("::");
        spec.types.insert(
            type_key,
            format!(
                "pub struct {}(pub ::std::sync::Mutex<::core::option::Option<{inner}>>);",
                baml_codegen::escape(&name)
            ),
        );
    }
    for f in boundary.bound_fns.keys() {
        let fn_key = key(&cx.ns_of(f.id), &cx.rust_fns.borrow()[f]);
        if !written.contains(&fn_key) {
            continue;
        }
        let body = match g.binding(&cx.k.fun_decls[f.id], f, &fn_key) {
            Ok((caller, body)) => {
                if let Some((file, caller)) = caller {
                    spec.outlines.entry(file).or_default().push(caller);
                }
                body
            }
            // Nothing that `main` or a test runs calls it (see
            // `boundary::uncallable`), or it is test-only code, which only
            // tests call and the native build has none of.
            Err(why) => format!(
                "panic!(\"{{}}\", {:?})",
                format!("{}: the shim can't call it: {why}", cx.item_key(f.id))
            ),
        };
        spec.functions.insert(fn_key, body);
    }
    for ((t, a), name) in cx.accessors.borrow().iter() {
        let fn_key = key(&cx.ns_of(t.id), name);
        if !written.contains(&fn_key) {
            continue;
        }
        let body = g
            .accessor(t, a)
            .unwrap_or_else(|why| format!("panic!(\"{{}}\", {:?})", format!("{name}: {why}")));
        spec.functions.insert(fn_key, body);
    }
    let outlines = boundary
        .outlines
        .iter()
        .flat_map(|(f, os)| os.iter().enumerate().map(move |(i, o)| (*f, i, o)));
    for (f, i, o) in outlines {
        let name = outline::name(cx, f, i);
        let fn_key = key(&cx.ns_of(f), &name);
        if !written.contains(&fn_key) {
            continue;
        }
        let (item, body) = g.outline(f, &name, o).unwrap_or_else(|why| {
            panic!("{}: an outline no function is of: {why}", cx.item_key(f))
        });
        let file = spec.outlines.entry(o.file.clone()).or_default();
        file.push(Outlined {
            key: fn_key.clone(),
            modules: o.modules.clone(),
            item,
            absent: None,
        });
        spec.functions.insert(fn_key, body);
    }
    for (_, f) in g.conversions.into_inner().into_values() {
        spec.conversions.push(f);
    }
    if cx.support.borrow().contains(&crate::cx::Support::Os) {
        crate::os::fill(&mut spec);
    }
    if cx.support.borrow().contains(&crate::cx::Support::Process) {
        crate::process::fill(&mut spec);
    }
    spec
}

/// Whether the BAML class of a field's owner reaches itself through a field
/// of type `t` with no list between them. The class's struct boxes what does.
/// A handle is a class of its own, whatever its type holds.
fn reaches(cx: &Cx, owner: TypeDeclId, t: &Ty) -> bool {
    fn holds(cx: &Cx, t: &Ty, target: TypeDeclId, seen: &mut BTreeSet<TypeDeclId>) -> bool {
        let TyKind::Adt(r) = t.kind() else {
            return false;
        };
        if cx.rust_type_ref(r).is_some() {
            return false;
        }
        match cx.adt(r) {
            Adt::Box | Adt::Shared | Adt::Option | Adt::Tuple => {
                r.generics.types.iter().any(|t| holds(cx, t, target, seen))
            }
            Adt::Struct(_) | Adt::UnitEnum(_) | Adt::DataEnum(_) => {
                r.id == target
                    || seen.insert(r.id)
                        && boundary::field_types(cx, r.id)
                            .iter()
                            .any(|f| holds(cx, f, target, seen))
            }
            _ => false,
        }
    }
    holds(cx, t, owner, &mut BTreeSet::new())
}

struct Gen<'c, 'a> {
    cx: &'c Cx<'a>,
    sources: &'c Sources,
    outliner: &'c outline::Outliner<'c, 'a>,
    by_value: &'c BTreeSet<TypeDeclId>,
    known: &'c Known,
    /// The next number for a local a conversion binds.
    fresh: Cell<usize>,
    /// The functions that convert plain types, by name, each empty until
    /// its body is made.
    conversions: RefCell<BTreeMap<String, (TypeDeclId, String)>>,
}

/// Statements and temporaries a body builds before its call.
#[derive(Default)]
struct Body {
    lets: Vec<String>,
    n: usize,
    /// The new contents of each `&mut` parameter that crosses by copy.
    outs: Vec<String>,
    /// Statements that follow the result: they give back what was lent.
    after: Vec<String>,
}

impl Body {
    fn temp(&mut self, value: &str) -> String {
        let t = format!("__t{}", self.n);
        self.n += 1;
        self.lets.push(format!("let mut {t} = {value};"));
        t
    }

    /// The whole body, which gives `result`.
    fn ending_in(self, result: String) -> String {
        let mut lines = self.lets;
        if self.after.is_empty() {
            lines.push(result);
        } else {
            lines.push(format!("let __out = {result};"));
            lines.extend(self.after);
            lines.push("__out".to_owned());
        }
        if lines.iter().any(|l| l.contains("__arena")) {
            let arena = "let __arena = &crate::port_shim::Arena::default();";
            lines.insert(0, arena.to_owned());
        }
        lines.join("\n")
    }
}

impl<'c, 'a> Gen<'c, 'a> {
    fn new(
        cx: &'c Cx<'a>,
        sources: &'c Sources,
        outliner: &'c outline::Outliner<'c, 'a>,
        by_value: &'c BTreeSet<TypeDeclId>,
        known: &'c Known,
    ) -> Self {
        Gen {
            cx,
            sources,
            outliner,
            by_value,
            known,
            fresh: Cell::new(0),
            conversions: RefCell::default(),
        }
    }

    /// The body of the binding `key` for the use `f` of `d`, with the
    /// function that calls `d` for it when a macro makes `d` a test, or why
    /// nothing can call the use.
    fn binding(
        &self,
        d: &FunDecl,
        f: &FnInst,
        key: &str,
    ) -> Result<(Option<(PathBuf, Outlined)>, String), String> {
        let made = self.made_test(f.id);
        let caller = made.then(|| self.test_caller(d, key)).transpose()?;
        Ok((caller, self.body(d, f)?))
    }

    /// Whether `id` is compiled only for tests.
    fn test_only(&self, id: impl Into<ItemId>) -> bool {
        test_only(self.cx, self.sources, id)
    }

    fn source_path(&self, id: impl Into<ItemId>) -> String {
        source_path(self.cx, id)
    }

    /// Whether the native build compiles `id`: its crate has sources, and it
    /// is not test-only.
    fn available(&self, id: impl Into<ItemId> + Copy) -> bool {
        let id = id.into();
        if let Some(known) = self.known.available.borrow().get(&id) {
            return *known;
        }
        let path = self.source_path(id);
        let krate = path.split("::").next().unwrap_or_default();
        let available = self.sources.has_crate(krate) && !self.test_only(id);
        self.known.available.borrow_mut().insert(id, available);
        available
    }

    /// Whether `f` is a test that a macro writes, in a crate whose copy is
    /// compiled as for its tests. The copy has the function as it is
    /// written, so what the macro makes of it is there, as the test the
    /// harness calls if the macro leaves a function where no harness is,
    /// and not at all if it leaves a `#[test]`, which rustc then removes.
    /// Only the build tells which. So the binding calls the function through
    /// one generated next to it (see [`Self::test_caller`]), which calls a
    /// function that panics where the test is not there.
    fn made_test(&self, f: FunDeclId) -> bool {
        let d = &self.cx.k.fun_decls[f];
        let path = self.source_path(f);
        let krate = path.split("::").next().unwrap_or_default();
        matches!(d.src, FunSource::Normal)
            && crate::emit::is_test(d)
            && self.sources.is_tested(krate)
            && !self.sources.has_test(&path)
    }

    /// What [`Self::made_test_path`] names.
    fn made_test_name(&self, f: FunDeclId) -> String {
        format!("{}__test", self.cx.short(f))
    }

    /// The path of the generated function that calls the test `f`.
    fn made_test_path(&self, f: FunDeclId) -> Result<String, String> {
        let name = ident(&self.made_test_name(f));
        Ok(format!(
            "{}::{}::{name}",
            self.module_path(f)?,
            outline::MODULE
        ))
    }

    /// The function that calls the test `d` a macro writes, for the binding
    /// `key`, with the patched file it goes in: the test as its module has
    /// it, which is the one written beside it where the macro left none.
    fn test_caller(&self, d: &FunDecl, key: &str) -> Result<(PathBuf, Outlined), String> {
        if !d.signature.inputs.is_empty() || crate::boundary::is_generic(self.cx, d.def_id) {
            return Err("a test with parameters".into());
        }
        let (file, modules) = self.outliner.written_in(d)?;
        let test = ident(&self.cx.short(d.def_id));
        let caller = ident(&self.made_test_name(d.def_id));
        let result = self.ty(&d.signature.output)?;
        let why = format!(
            "{}: a macro makes it a test, which only the test harness has",
            self.cx.item_key(d.def_id)
        );
        let outlined = Outlined {
            key: key.to_owned(),
            modules,
            item: format!("pub fn {caller}() -> {result} {{ super::{test}() }}"),
            absent: Some(format!(
                "pub fn {test}() -> {result} {{ ::core::panic!(\"{{}}\", {why:?}) }}"
            )),
        };
        Ok((file, outlined))
    }

    /// The path of a local item, from its crate: `::krate::a::Name`.
    fn item_path(&self, id: impl Into<ItemId>) -> Result<String, String> {
        Ok(self.path(&self.segments(id)?))
    }

    /// The names on the path of a local item.
    fn segments(&self, id: impl Into<ItemId>) -> Result<Vec<String>, String> {
        let n = self.cx.k.item_name(id);
        let mut segs = vec![];
        for e in n.elems() {
            let PathElem::Ident(s, _) = e else {
                return Err(format!("{} has no path", self.cx.key(n)));
            };
            segs.push(s.to_string());
        }
        Ok(segs)
    }

    /// The path a local function that is no method is called by.
    fn fn_path(&self, f: FunDeclId) -> Result<String, String> {
        let path = self.sources.fn_path(&self.segments(f)?.join("::"));
        let segs: Vec<String> = path.split("::").map(str::to_owned).collect();
        Ok(self.path(&segs))
    }

    /// The path of the module `f` or the impl it is in is declared in.
    fn module_path(&self, f: FunDeclId) -> Result<String, String> {
        let n = self.cx.k.item_name(f);
        let mut segs: Vec<String> = n
            .elems()
            .map_while(|e| match e {
                PathElem::Ident(s, _) => Some(s.to_string()),
                _ => None,
            })
            .collect();
        if segs.len() == n.elems().count() {
            segs.pop();
        }
        if segs.is_empty() {
            return Err(format!("{} has no module", self.cx.key(n)));
        }
        Ok(self.path(&segs))
    }

    /// The path user code reaches the item `segs` names by.
    fn path(&self, segs: &[String]) -> String {
        let path = self.sources.public_path(&segs.join("::"));
        path.split("::").fold(String::new(), |mut out, s| {
            out.push_str("::");
            out.push_str(&ident(s));
            out
        })
    }

    /// The Rust type a handle holds: the type, at the use's arguments.
    fn type_path(&self, t: &TypeInst) -> Result<String, String> {
        let path = self.item_path(t.id)?;
        if t.is_whole() {
            return Ok(path);
        }
        let args = t
            .args
            .types
            .iter()
            .map(|a| self.ty(a))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(format!("{path}<{}>", args.join(", ")))
    }

    /// The type arguments of the call of `d` for the use `f`, where rustc
    /// can't infer them: a type parameter of the function that its signature
    /// leaves out. `own` tells the parameters of the function from those of
    /// the impl it is in.
    fn type_args(
        &self,
        d: &FunDecl,
        f: &FnInst,
        own: impl Fn(TypeVarId) -> bool,
    ) -> Result<String, String> {
        let (of, args) = match self.cx.copy_origins.get(&d.def_id) {
            Some((of, args)) => (&self.cx.k.fun_decls[*of], args),
            None if f.is_whole() => return Ok(String::new()),
            None => (d, &f.args),
        };
        let mut inferred = BTreeSet::new();
        let signature = of.signature.inputs.iter().chain([&of.signature.output]);
        for t in signature {
            t.visit_once(|v: &TypeDbVar| {
                inferred.insert(crate::iter::var(*v));
            });
        }
        let mut own = of.generics.types.iter().filter(|p| own(p.index)).peekable();
        if own.peek().is_none() || own.clone().all(|p| inferred.contains(&p.index)) {
            return Ok(String::new());
        }
        let named = own
            .map(|p| match args.types.get(p.index) {
                Some(_) if p.name.starts_with("impl ") => {
                    Err("a type parameter the call can't name".to_owned())
                }
                Some(t) => self.ty(t),
                None => Err("a type parameter with no argument".to_owned()),
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(format!("::<{}>", named.join(", ")))
    }

    /// The binding body for the use `f` of `d`. A generic function's own
    /// type arguments are left to rustc, which infers them from the
    /// arguments' and the result's types, but for [`Self::type_args`].
    fn body(&self, d: &FunDecl, f: &FnInst) -> Result<String, String> {
        let sig = boundary::signature(self.cx, d, f);
        let made = self.made_test(d.def_id);
        if !made && !self.available(d.def_id) {
            return Err("its crate's sources are missing or it is only compiled for tests".into());
        }
        if self.sources.gives_opaque(&self.source_path(d.def_id)) {
            return Err("it gives an `impl Trait`, a type the bindings can't name".into());
        }
        if let FunSource::TraitImpl { trait_ref, .. } = &d.src
            && self.cx.item_key(trait_ref.id) == "core::ops::drop::Drop"
        {
            // `Drop::drop` can't be called, and the drop must consume the
            // value: dropping it runs `Drop::drop`.
            return Ok(format!("::core::mem::drop({});", Self::take("__p0")));
        }
        let mut b = Body::default();
        let args = sig
            .inputs
            .iter()
            .enumerate()
            .map(|(i, t)| self.param(&mut b, t, &format!("__p{i}")))
            .collect::<Result<Vec<_>, _>>()?;
        let handed_back = boundary::returned_param(self.cx, d, f);
        let mut args = args;
        if let Some(i) = handed_back {
            let given = std::mem::replace(&mut args[i], "__given".into());
            b.lets.push(format!("let __given = {given};"));
            b.lets
                .push("let __at = ::core::ptr::from_ref(&*__given);".into());
        }
        let args = args.join(", ");
        let call = match &d.src {
            FunSource::Normal if made => format!("{}({args})", self.made_test_path(d.def_id)?),
            FunSource::Normal => format!(
                "{}{}({args})",
                self.fn_path(d.def_id)?,
                self.type_args(d, f, |_| true)?
            ),
            FunSource::AdtConstructor => format!("{}({args})", self.item_path(d.def_id)?),
            FunSource::InherentImpl { self_ty } => {
                // An impl's own parameters are those its type names.
                let mut of_impl = BTreeSet::new();
                let declared = match self.cx.copy_origins.get(&d.def_id) {
                    Some((of, _)) => match &self.cx.k.fun_decls[*of].src {
                        FunSource::InherentImpl { self_ty } => self_ty,
                        _ => return Err("a copy of a method that is of no impl".into()),
                    },
                    None => self_ty,
                };
                declared.visit_once(|v: &TypeDbVar| {
                    of_impl.insert(crate::iter::var(*v));
                });
                let self_ty = if f.is_whole() {
                    self_ty.clone()
                } else {
                    crate::inst::instantiate(self_ty.clone(), &f.args)
                };
                let module = self
                    .cx
                    .k
                    .item_name(d.def_id)
                    .elems()
                    .map_while(|e| match e {
                        PathElem::Ident(s, _) => Some(s.to_string()),
                        _ => None,
                    });
                let module = module.collect::<Vec<_>>().join("::");
                let name = self.cx.short(d.def_id);
                format!(
                    "<{}>::{}{}({args})",
                    self.ty(&self_ty)?,
                    ident(&self.sources.method_name(&module, &name)),
                    self.type_args(d, f, |v| !of_impl.contains(&v))?
                )
            }
            // A method the trait gives is called as one an impl has: on
            // the trait, for the type the use is of.
            FunSource::TraitImpl { trait_ref, .. } | FunSource::TraitDefault { trait_ref, .. } => {
                format!(
                    "{}::{}({args})",
                    self.implemented(trait_ref, d, f)?,
                    ident(&self.cx.short(d.def_id))
                )
            }
            FunSource::GlobalInitializer(g) => self.global_path(g.id)?,
            other => return Err(format!("{other:?}")),
        };
        // The future of an `async fn` runs to its end here.
        let rust = boundary::rust_signature(self.cx, d, f);
        let awaited = self.cx.awaited(d, &rust).is_some();
        let call = if awaited {
            format!("crate::port_futures::block_on({call})")
        } else {
            call
        };
        let out = &sig.output;
        let same = "assert!(::core::ptr::eq(__same, __at), \"returned another value\")";
        let call = match handed_back {
            Some(_) if self.cx.is_unit(out) => format!("{{ let __same = {call}; {same}; }}"),
            Some(_) => format!("{call}.map(|__same| {same})"),
            None => call,
        };
        let apart = self.cx.apart(d, &sig);
        let result = if !b.outs.is_empty() || apart.is_some() {
            let ret = if matches!(out.kind(), TyKind::Never) || self.cx.is_unit(out) {
                format!("{{ {call}; }}")
            } else if let Some((ok, error, how)) = apart {
                b.lets.push(format!("let __r: {} = {call};", self.ty(out)?));
                let arms = self.apart_arms(ok, error, how)?;
                b.lets.push(format!("let __apart = match __r {{{arms} }};"));
                match how {
                    Apart::Unit => "__apart".to_owned(),
                    _ => "__apart.0, __apart.1".to_owned(),
                }
            } else {
                let r = self.result(out, "__r", false)?;
                format!("{{ let __r: {} = {call}; {r} }}", self.ty(out)?)
            };
            if b.outs.is_empty() && apart.is_some_and(|(_, _, how)| how == Apart::Unit) {
                ret
            } else {
                let all = std::iter::once(&ret).chain(&b.outs);
                format!(
                    "({})",
                    all.map(String::as_str).collect::<Vec<_>>().join(", ")
                )
            }
        } else if matches!(out.kind(), TyKind::Never) || self.cx.is_unit(out) {
            call
        } else if let TyKind::Adt(r) = out.kind()
            && self.cx.adt(r) == Adt::Result
        {
            let arg = |i: usize| &r.generics.types[charon_lib::ast::TypeVarId::new(i)];
            let ok = if self.cx.is_unit(arg(0)) {
                "()".to_owned()
            } else {
                self.result(arg(0), "__v", false)?
            };
            let err = self.thrown(arg(1))?;
            format!(
                "let __r: {} = {call};\nmatch __r {{ ::core::result::Result::Ok(__v) => ::core::result::Result::Ok({ok}), ::core::result::Result::Err(__e) => ::core::result::Result::Err({err}) }}",
                self.ty(out)?
            )
        } else if let Some((ok, error)) = self.cx.transposed(out) {
            format!(
                "let __r: {} = {call};\nmatch __r {{ ::core::option::Option::None => ::core::result::Result::Ok(::core::option::Option::None), ::core::option::Option::Some(::core::result::Result::Ok(__v)) => ::core::result::Result::Ok(::core::option::Option::Some({})), ::core::option::Option::Some(::core::result::Result::Err(__e)) => ::core::result::Result::Err({}) }}",
                self.ty(out)?,
                self.result(ok, "__v", false)?,
                self.thrown(error)?
            )
        } else {
            let r = self.result(out, "__r", false)?;
            format!("let __r: {} = {call};\n{r}", self.ty(out)?)
        };
        let body = b.ending_in(result);
        if !awaited {
            return Ok(body);
        }
        // An `async` binding owns its arguments, and a thread that may wait
        // runs the future: what it borrows of a handle stays locked until
        // then, as for any call, and the future need not be `Send`.
        let texts = sig.inputs.iter().enumerate().filter_map(|(i, t)| {
            let text = self.cx.ty(t, &d.generics) == baml_codegen::Ty::String;
            text.then(|| format!("let __p{i}: &str = &__p{i};\n"))
        });
        let texts: String = texts.collect();
        Ok(format!(
            "baml.spawn_blocking(move || {{\n{texts}{body}\n}}).await"
        ))
    }

    /// What a binding throws for the Rust error `__e` of type `t`.
    fn thrown(&self, t: &Ty) -> Result<String, String> {
        // A binding that throws a union has an error enum of its own, which
        // each member converts into.
        if let TyKind::Adt(r) = t.kind()
            && self.by_value.contains(&r.id)
            && let TypeDeclKind::Enum(vs) = &self.cx.k.type_decls[r.id].kind
            && vs.len() > 1
            && vs.iter().any(|v| !v.fields.is_empty())
        {
            return self.conversion("throw", r.id, "__e", || {
                let into = vs.iter().map(|v| {
                    let class = self.binding_class(r.id, Some(v));
                    format!("{class}: ::core::convert::Into<E>")
                });
                let class = |made: &str, _: &str| format!("::core::convert::Into::into({made})");
                Ok((
                    format!(
                        "<E>(v: {}) -> E where {}",
                        self.adt_ty(r)?,
                        into.collect::<Vec<_>>().join(", ")
                    ),
                    self.variants_to_binding(r.id, vs, class)?,
                ))
            });
        }
        if let TyKind::Adt(r) = t.kind()
            && (matches!(self.cx.adt(r), Adt::Vec | Adt::Option | Adt::Tuple)
                || self.cx.std_entries(r).is_some())
        {
            return Err(format!(
                "it throws a {}, which no binding can",
                self.cx.ty_str(t)
            ));
        }
        Ok(format!(
            "{TYPES}::Throws::Error({})",
            self.result(t, "__e", true)?
        ))
    }

    /// The generated function `name` that is the outline `o` of `f`, and
    /// the body of the binding that calls it.
    fn outline(&self, f: FunDeclId, name: &str, o: &Outline) -> Result<(String, String), String> {
        let name = ident(name);
        let module = self.module_path(f)?;
        let mut b = Body::default();
        let mut params = vec![];
        let mut args = vec![];
        let mut prelude = String::new();
        for (i, p) in o.params.iter().enumerate() {
            let ty = p.param_ty();
            let name = p.rust_name();
            let name = match p.pass {
                Pass::Borrow(RefKind::Shared) => name.to_owned(),
                // The function may have declared it `mut`, and the statements
                // borrow it anew.
                Pass::Borrow(RefKind::Mut) | Pass::Value | Pass::Replaced => format!("mut {name}"),
                Pass::Refilled => {
                    let at = outline::AT;
                    let _ = write!(prelude, "let {name} = &mut {at}{name};");
                    format!("mut {at}{name}")
                }
            };
            params.push(format!("{name}: {}", self.ty(&ty)?));
            let v = format!("__p{i}");
            args.push(match self.lent_to(&ty) {
                Some((inner, kind)) => self.lend(&mut b, inner, kind, &v)?,
                None => self.param(&mut b, &ty, &v)?,
            });
        }
        let call = format!("{module}::{}::{name}({})", outline::MODULE, args.join(", "));
        let set: Vec<String> = o.results.iter().map(outline::SetLocal::source).collect();
        let set_tys = o
            .results
            .iter()
            .map(|r| self.ty(&r.ty))
            .collect::<Result<Vec<_>, _>>()?;
        let (set, set_ty) = match (set.as_slice(), set_tys.as_slice()) {
            ([one], [ty]) => (one.clone(), ty.clone()),
            _ => (
                format!("({})", set.join(", ")),
                format!("({})", set_tys.join(", ")),
            ),
        };
        let some = |x: &str| format!("::core::option::Option::Some({x})");
        let option = |t: &str| format!("::core::option::Option<{t}>");
        let (ret, rest) = match &o.exit {
            Exit::Finishes => (set_ty, Some(set)),
            Exit::ReturnsUnit if o.results.is_empty() => ("bool".to_owned(), Some("false".into())),
            Exit::ReturnsUnit => (option(&set_ty), Some(some(&set))),
            Exit::Returns(t) => (
                option(&self.ty(t)?),
                Some("::core::option::Option::None".into()),
            ),
            Exit::Always(t) => (self.ty(t)?, None),
        };
        let results = |v: &str| -> Result<String, String> {
            let [one] = o.results.as_slice() else {
                let t = self.fresh();
                let names: Vec<String> = (0..o.results.len()).map(|i| format!("{t}_{i}")).collect();
                let parts = o
                    .results
                    .iter()
                    .zip(&names)
                    .map(|(r, name)| self.set_local(&r.ty, name))
                    .collect::<Result<Vec<_>, _>>()?;
                return Ok(format!(
                    "{{ let ({}) = {v}; ({}) }}",
                    names.join(", "),
                    parts.join(", ")
                ));
            };
            self.set_local(&one.ty, v)
        };
        let value = |v: &str| -> Result<String, String> {
            Ok(match &o.exit {
                Exit::Finishes | Exit::ReturnsUnit if o.results.is_empty() => v.to_owned(),
                Exit::Finishes => results(v)?,
                Exit::ReturnsUnit => format!("{v}.map(|x| {})", results("x")?),
                Exit::Returns(t) => format!("{v}.map(|x| {})", self.result(t, "x", false)?),
                Exit::Always(t) => self.result(t, v, false)?,
            })
        };
        let news = b.outs.join(", ");
        let (ret, rest, result) = match &o.throws {
            None if b.outs.is_empty() => (ret, rest, value(&call)?),
            None => (
                ret,
                rest,
                format!("{{ let __v = {call}; ({}, {news}) }}", value("__v")?),
            ),
            Some(e) if !b.outs.is_empty() => {
                let generics = &self.cx.k.fun_decls[f].generics;
                let (given, none) = match o.value_apart(self.cx, generics) {
                    None => (String::new(), String::new()),
                    Some((_, false)) => (
                        format!("{}, ", value("__v")?),
                        "::core::option::Option::None, ".to_owned(),
                    ),
                    Some((_, true)) => (
                        format!("{}, ", some(&value("__v")?)),
                        "::core::option::Option::None, ".to_owned(),
                    ),
                };
                let error = some(&self.result(e, "__e", false)?);
                (
                    format!("::core::result::Result<{ret}, {}>", self.ty(e)?),
                    rest.map(|rest| format!("::core::result::Result::Ok({rest})")),
                    format!(
                        "match {call} {{ ::core::result::Result::Ok(__v) => (::core::option::Option::None, {given}{news}), ::core::result::Result::Err(__e) => ({error}, {none}{news}) }}"
                    ),
                )
            }
            Some(e) => (
                format!("::core::result::Result<{ret}, {}>", self.ty(e)?),
                rest.map(|rest| format!("::core::result::Result::Ok({rest})")),
                format!(
                    "match {call} {{ ::core::result::Result::Ok(__v) => ::core::result::Result::Ok({}), ::core::result::Result::Err(__e) => ::core::result::Result::Err({}) }}",
                    value("__v")?,
                    self.thrown(e)?
                ),
            ),
        };
        let signature = format!("pub fn {name}({}) -> {ret}", params.join(", "));
        let krate = module
            .trim_start_matches("::")
            .split("::")
            .next()
            .unwrap_or_default();
        let self_ty = match &o.self_ty {
            Some(t) => {
                let alias = format!("type {} = {};", outline::SELF_TY, self.ty(t)?);
                quote::ToTokens::to_token_stream(&inside_crate(&alias, krate)?).to_string()
            }
            None => String::new(),
        };
        let item = format!(
            "{} {{ {self_ty} {prelude} {} {} }}",
            outline_signature(&signature, krate)?,
            o.source,
            rest.unwrap_or_default()
        );
        Ok((item, b.ending_in(result)))
    }

    /// What `t` refers to and how, when it is a reference to what holds
    /// handles and is none: a value BAML has, which the statements are lent.
    fn lent_to<'t>(&self, t: &'t Ty) -> Option<(&'t Ty, RefKind)> {
        let TyKind::Ref(_, inner, kind) = t.kind() else {
            return None;
        };
        let handle = self.cx.static_ref(t).is_some()
            || matches!(inner.kind(), TyKind::Adt(r) if self.handle(r).is_some());
        (!handle && self.carries(inner)).then_some((inner, *kind))
    }

    /// Whether a value of `t` holds a handle that crossing takes what it
    /// holds from: one of a value, not of a static reference.
    fn carries(&self, t: &Ty) -> bool {
        fn holds(g: &Gen, t: &Ty, seen: &mut BTreeSet<TypeDeclId>) -> bool {
            if g.cx.static_ref(t).is_some() {
                return false;
            }
            match t.kind() {
                TyKind::Ref(_, t, _) | TyKind::Array(t, ..) | TyKind::Slice(t, _) => {
                    holds(g, t, seen)
                }
                TyKind::Adt(r) => {
                    g.cx.rust_type_name(r).is_some()
                        || r.generics.types.iter().any(|t| holds(g, t, seen))
                        || g.by_value.contains(&r.id)
                            && seen.insert(r.id)
                            && boundary::field_types(g.cx, r.id)
                                .iter()
                                .any(|t| holds(g, t, seen))
                }
                _ => false,
            }
        }
        holds(self, t, &mut BTreeSet::new())
    }

    /// A reference to the Rust value of `t` built from the binding parameter
    /// `v`, which takes what its handles hold. A `&mut` gives the binding of
    /// what it has when the call ends as a new value; what a `&` has then
    /// goes back in the same handles, which BAML may name elsewhere.
    fn lend(&self, b: &mut Body, t: &Ty, kind: RefKind, v: &str) -> Result<String, String> {
        match kind {
            RefKind::Mut => {
                let value = b.temp(&self.top(t, v)?);
                b.outs.push(self.result(t, &value, false)?);
                Ok(format!("&mut {value}"))
            }
            RefKind::Shared => {
                let kept = b.temp(&format!("::core::clone::Clone::clone(&{v})"));
                let value = b.temp(&self.top(t, v)?);
                b.after
                    .push(self.give_back(t, &format!("(&{kept})"), &value)?);
                Ok(format!("&{value}"))
            }
        }
    }

    /// Statements that put what the handles of `new`, a Rust value of `t`,
    /// hold in those of `old`, a reference to the binding it was built from.
    fn give_back(&self, t: &Ty, old: &str, new: &str) -> Result<String, String> {
        if !self.carries(t) {
            return Ok(String::new());
        }
        let TyKind::Adt(r) = t.kind() else {
            return Err(format!("lent type {}", self.cx.ty_str(t)));
        };
        if let Some(h) = self.handle(r) {
            let held = Self::held(&h, old);
            return Ok(format!(
                "*{held}.0.lock().expect(\"handle poisoned\") = ::core::option::Option::Some({new});"
            ));
        }
        let arg = |i: usize| &r.generics.types[TypeVarId::new(i)];
        let s = self.fresh();
        let (o, n) = (format!("{s}_o"), format!("{s}_n"));
        Ok(match self.cx.adt(r) {
            Adt::Option => format!(
                "if let (::core::option::Option::Some({o}), ::core::option::Option::Some({n})) = ({old}.as_ref(), {new}) {{ {} }}",
                self.give_back(arg(0), &o, &n)?
            ),
            Adt::Vec => format!(
                "for ({o}, {n}) in {old}.iter().zip({new}) {{ {} }}",
                self.give_back(arg(0), &o, &n)?
            ),
            Adt::Box if !matches!(arg(0).kind(), TyKind::Slice(..)) => {
                self.give_back(arg(0), old, &format!("(*{new})"))?
            }
            Adt::Tuple => {
                let n = r.generics.types.iter().count();
                let names: Vec<String> = (0..n).map(|i| format!("{s}_{i}")).collect();
                let parts = (0..n)
                    .map(|i| self.give_back(arg(i), &format!("(&{old}.{i})"), &names[i]))
                    .collect::<Result<Vec<_>, _>>()?;
                format!("let ({},) = {new}; {}", names.join(", "), parts.concat())
            }
            Adt::Struct(_) if self.by_value.contains(&r.id) && !self.has_lifetimes(r.id) => {
                let given = self.conversion("give_back", r.id, &format!("{old}, {new}"), || {
                    let TypeDeclKind::Struct(fs) = &self.cx.k.type_decls[r.id].kind else {
                        return Err(format!("type {}", self.cx.item_key(r.id)));
                    };
                    let mut pat = vec![];
                    let mut body = String::new();
                    for (i, f) in fs.iter_enumerated() {
                        if !self.carries(&f.ty) {
                            pat.push(format!("{}: _", rust_field(f, i)));
                            continue;
                        }
                        let local = format!("v_{}", i.index());
                        pat.push(format!("{}: {local}", rust_field(f, i)));
                        let name = binding_ident(&crate::cx::positional_or_named(f, i));
                        body += &self.give_back(&f.ty, &format!("(&old.{name})"), &local)?;
                    }
                    Ok((
                        format!(
                            "(old: &{}, v: {})",
                            self.binding_class(r.id, None),
                            self.adt_ty(r)?
                        ),
                        format!(
                            "let {} {{ {} }} = v; {body}",
                            self.item_path(r.id)?,
                            pat.join(", ")
                        ),
                    ))
                })?;
                format!("{given};")
            }
            other => return Err(format!("lent type {other:?}")),
        })
    }

    /// The binding value of a local an outline sets, `v` of type `t`; see
    /// [`outline::SetLocal::crossing_ty`].
    fn set_local(&self, t: &Ty, v: &str) -> Result<String, String> {
        let Some((ok, error)) = self.cx.result_args(t) else {
            return self.result(t, v, false);
        };
        let how = if self.cx.is_unit(ok) {
            Apart::Unit
        } else {
            Apart::Value
        };
        Ok(format!(
            "match {v} {{{} }}",
            self.apart_arms(ok, error, how)?
        ))
    }

    /// The arms of a match that give the error and the value of a `Result`
    /// of `ok` and `error` apart, as `how` says.
    fn apart_arms(&self, ok: &Ty, error: &Ty, how: Apart) -> Result<String, String> {
        let some = "::core::option::Option::Some";
        let none = "::core::option::Option::None";
        let error = self.result(error, "__e", false)?;
        let (value, empty) = match how {
            Apart::Unit => (String::new(), String::new()),
            Apart::Nullable => (
                format!(", {}", self.result(ok, "__v", false)?),
                format!(", {none}"),
            ),
            Apart::Value | Apart::Inner => (
                format!(", {some}({})", self.result(ok, "__v", false)?),
                format!(", {none}"),
            ),
        };
        let (wrap, neither) = match how {
            Apart::Inner => (some, format!(" {none} => ({none}{empty}),")),
            _ => ("", String::new()),
        };
        Ok(format!(
            "{neither} {wrap}(::core::result::Result::Ok(__v)) => ({none}{value}), {wrap}(::core::result::Result::Err(__e)) => ({some}({error}){empty})"
        ))
    }

    /// A global's path; an associated const is qualified by its type.
    fn global_path(&self, id: GlobalDeclId) -> Result<String, String> {
        let g = &self.cx.k.global_decls[id];
        let name = &g.item_meta.name;
        let Some(PathElem::Ident(last, _)) = name.elems().last() else {
            return Err(format!("{} has no path", self.cx.key(name)));
        };
        if let GlobalSource::TraitImpl {
            impl_ref,
            trait_ref,
            ..
        } = &g.src
        {
            let imp = &self.cx.k.trait_impls[impl_ref.id];
            let self_ty = imp
                .impl_trait
                .generics
                .types
                .iter()
                .next()
                .ok_or("a trait impl without a `Self`")?;
            return Ok(format!(
                "<{} as {}>::{}",
                self.ty(self_ty)?,
                self.trait_path(trait_ref.id)?,
                ident(last)
            ));
        }
        if let Some(PathElem::Impl(ImplElem::Ty(t))) = name.elems().rev().nth(1) {
            return Ok(format!("<{}>::{}", self.ty(&t.skip_binder)?, ident(last)));
        }
        self.item_path(id)
    }

    /// A trait's path as user code names it.
    /// What a method of the impl of `of` that `d` is in is called on: the
    /// trait, or the type as the trait when no `self` tells rustc the type.
    fn implemented(&self, of: &TraitDeclRef, d: &FunDecl, f: &FnInst) -> Result<String, String> {
        let path = self.trait_path(of.id)?;
        if crate::cx::takes_self(&d.signature) {
            return Ok(path);
        }
        let mut types = vec![];
        for t in &of.generics.types {
            let t = if f.is_whole() {
                t.clone()
            } else {
                crate::inst::instantiate(t.clone(), &f.args)
            };
            types.push(self.ty(&t)?);
        }
        let Some((own, args)) = types.split_first() else {
            return Ok(path);
        };
        Ok(if args.is_empty() {
            format!("<{own} as {path}>")
        } else {
            format!("<{own} as {path}<{}>>", args.join(", "))
        })
    }

    fn trait_path(&self, id: impl Into<ItemId> + Copy) -> Result<String, String> {
        let key = self.cx.item_key(id);
        let segs: Vec<&str> = key.split("::").collect();
        let public = match segs.as_slice() {
            ["core", "ops", _, t] => format!("::core::ops::{t}"),
            ["core", "iter", "traits", _, t] => format!("::core::iter::{t}"),
            ["core", "str", "traits", t] => format!("::core::str::{t}"),
            ["alloc" | "core" | "std", "io", .., t] => format!("::std::io::{t}"),
            ["alloc", rest @ ..] => format!("::std::{}", rest.join("::")),
            ["core" | "std", ..] => format!("::{key}"),
            _ if self.available(id) => self.item_path(id)?,
            _ => return Err(format!("trait {key} has no known path")),
        };
        Ok(public)
    }

    /// `t` in Rust syntax. Only types that cross the boundary are printed.
    fn ty(&self, t: &Ty) -> Result<String, String> {
        if let Some(known) = self.known.types.borrow().get(t) {
            return known.clone();
        }
        let written = self.written(t);
        let mut types = self.known.types.borrow_mut();
        types.insert(t.clone(), written.clone());
        written
    }

    /// [`Self::ty`], when it is not known.
    fn written(&self, t: &Ty) -> Result<String, String> {
        Ok(match t.kind() {
            TyKind::Scalar(s) => scalar(*s),
            TyKind::Ref(Region::Static, inner, RefKind::Shared) => {
                format!("&'static {}", self.ty(inner)?)
            }
            TyKind::Ref(_, inner, RefKind::Shared) => format!("&{}", self.ty(inner)?),
            TyKind::Ref(_, inner, RefKind::Mut) => format!("&mut {}", self.ty(inner)?),
            TyKind::Slice(e, _) => format!("[{}]", self.ty(e)?),
            TyKind::Array(e, n, _) => format!("[{}; {}]", self.ty(e)?, array_len(n)?),
            // The compiler Charon is built for has `Infallible` be `!`,
            // which as a type argument only it accepts; the one that builds
            // the bindings has the enum, where the sources name it.
            TyKind::Never => "::core::convert::Infallible".into(),
            TyKind::Adt(r) => self.adt_ty(r)?,
            _ => return Err(format!("type {}", self.cx.ty_str(t))),
        })
    }

    fn adt_ty(&self, r: &TypeDeclRef) -> Result<String, String> {
        // Its hasher or allocator is the one std gives it, and is not written.
        if let Some((key, value)) = self.cx.std_entries(r) {
            let path = self.cx.item_key(r.id);
            let name = path.rsplit("::").next().unwrap_or_default();
            let mut args = self.ty(key)?;
            if let Some(value) = value {
                args = format!("{args}, {}", self.ty(value)?);
            }
            return Ok(format!("::std::collections::{name}<{args}>"));
        }
        let args = r
            .generics
            .types
            .iter()
            .map(|t| self.ty(t))
            .collect::<Result<Vec<_>, _>>()?;
        // A lifetime the source names `'static` is written, as what borrows
        // for less can't be put where it is asked for.
        let region = |region: &Region| match region {
            Region::Static => "'static".to_owned(),
            _ => "'_".to_owned(),
        };
        let with_regions = || {
            let regions = r.generics.regions.iter().map(region);
            regions.chain(args.iter().cloned()).collect::<Vec<_>>()
        };
        Ok(match self.cx.adt(r) {
            Adt::Unit => "()".into(),
            Adt::Tuple => format!("({},)", args.join(", ")),
            Adt::Str => "str".into(),
            Adt::String => "::std::string::String".into(),
            Adt::Box => format!("::std::boxed::Box<{}>", args[0]),
            Adt::Vec => format!("::std::vec::Vec<{}>", args[0]),
            Adt::Shared if crate::cx::is_rc(&self.cx.item_key(r.id)) => {
                format!("::std::rc::Rc<{}>", args[0])
            }
            Adt::Shared => format!("::std::sync::Arc<{}>", args[0]),
            Adt::Option => format!("::core::option::Option<{}>", args[0]),
            Adt::Result => format!("::core::result::Result<{}, {}>", args[0], args[1]),
            Adt::Foreign(k) if k == EXIT_CODE => "::std::process::ExitCode".into(),
            _ if let Some(path) = self.cx.os_text(r) => path.into(),
            _ if let Some(path) = crate::os::handle(self.cx, r.id).and_then(crate::os::path) => {
                path.into()
            }
            _ if let Some(e) = self.cx.std_error(r) => match e {
                StdError::Io => "::std::io::Error",
                StdError::ParseInt => "::core::num::ParseIntError",
                StdError::TryFromInt => "::core::num::TryFromIntError",
            }
            .into(),
            _ if let Some((_, inclusive)) = self.cx.int_range(r) => {
                let name = if inclusive { "RangeInclusive" } else { "Range" };
                format!("::core::ops::{name}<{}>", args[0])
            }
            _ if self.cx.is_ordering(r) => ORDERING.0.into(),
            _ if let Some(n) = self.cx.std_number(r) => match n {
                StdNumber::NonZero => format!("::core::num::NonZero<{}>", args[0]),
                StdNumber::Ipv4 => "::core::net::Ipv4Addr".into(),
                StdNumber::Ipv6 => "::core::net::Ipv6Addr".into(),
            },
            _ if let Some(t) = self.cx.time(r) => match t {
                Time::Duration => "::core::time::Duration",
                Time::Instant => "::std::time::Instant",
                Time::System => "::std::time::SystemTime",
            }
            .into(),
            _ if let Some(t) = self.cx.cow_text(r) => {
                let lent = r
                    .generics
                    .regions
                    .iter()
                    .next()
                    .map_or("'_".to_owned(), region);
                format!("::std::borrow::Cow<{lent}, {}>", self.ty(t)?)
            }
            _ if self.available(r.id) && with_regions().is_empty() => self.item_path(r.id)?,
            _ if self.available(r.id) => {
                format!("{}<{}>", self.item_path(r.id)?, with_regions().join(", "))
            }
            other => return Err(format!("type {other:?}")),
        })
    }

    fn handle(&self, r: &TypeDeclRef) -> Option<String> {
        let name = self.cx.rust_type_name(r)?;
        let ns = self.cx.ns_of(r.id);
        let path: Vec<String> = ns
            .iter()
            .chain([&name])
            .map(|s| baml_codegen::escape(s))
            .collect();
        let path = path.iter().map(|s| ident(s)).collect::<Vec<_>>();
        Some(format!("crate::{HANDLES}::{}", path.join("::")))
    }

    /// A handle of type `r` that holds `v`; `nested` in anything but an option
    /// or a tuple.
    fn made(&self, r: &TypeDeclRef, v: &str, nested: bool) -> Option<String> {
        let h = self.handle(r)?;
        let made = format!(
            "::std::sync::Arc::new({h}(::std::sync::Mutex::new(::core::option::Option::Some({v}))))"
        );
        Some(if nested {
            format!("{TYPES}::rust_object({made})")
        } else {
            made
        })
    }

    fn holds_handle(&self, t: &Ty) -> bool {
        self.cx.mentions_rust_type(t)
    }

    /// The handle `v` of the class `h`, however it is held.
    fn held(h: &str, v: &str) -> String {
        format!("crate::port_shim::held::<{h}>(&{v})")
    }

    /// Takes the value out of the handle `h`.
    fn take(h: &str) -> String {
        format!("{h}.0.lock().expect(\"handle poisoned\").take().expect(\"handle was moved\")")
    }

    /// The static reference in the handle `h`.
    fn static_ref(h: &str) -> String {
        format!("*{h}.0.lock().expect(\"handle poisoned\").as_ref().expect(\"handle was moved\")")
    }

    /// An expression of type `t` built from the binding parameter `v`.
    fn param(&self, b: &mut Body, t: &Ty, v: &str) -> Result<String, String> {
        let (lent, borrow) = match t.kind() {
            TyKind::Ref(_, inner, RefKind::Shared) => (inner, "&"),
            _ => (t, ""),
        };
        if let TyKind::Adt(r) = lent.kind()
            && self.cx.holds_arguments(r.id)
        {
            let built = self.lent(r, v)?;
            return Ok(format!("{borrow}{}", b.temp(&built)));
        }
        match t.kind() {
            _ if self.cx.static_ref(t).is_some() => Ok(b.temp(&Self::static_ref(v))),
            TyKind::Ref(region, inner, kind) => {
                if let TyKind::Adt(r) = inner.kind()
                    && self.handle(r).is_some()
                {
                    let g = b.temp(&format!("{v}.0.lock().expect(\"handle poisoned\")"));
                    return Ok(match kind {
                        RefKind::Shared => format!("{g}.as_ref().expect(\"handle was moved\")"),
                        RefKind::Mut => format!("{g}.as_mut().expect(\"handle was moved\")"),
                    });
                }
                if let TyKind::Adt(r) = inner.kind()
                    && self.cx.adt(r) == Adt::Str
                {
                    if *region == Region::Static {
                        return Ok(format!("crate::port_shim::static_str({v})"));
                    }
                    return Ok(v.to_owned());
                }
                // Converting would move the value out of the handle, but the
                // callee only borrows it.
                if self.holds_handle(inner) {
                    return Err("borrows a handle inside a container".into());
                }
                let value = match inner.kind() {
                    TyKind::Slice(e, _) => {
                        format!(
                            "{v}.into_iter().map(|x| {}).collect::<::std::vec::Vec<_>>()",
                            self.nested(e, "x")?
                        )
                    }
                    TyKind::Array(e, n, _) => format!(
                        "<[{}; {}]>::try_from({v}.into_iter().map(|x| {}).collect::<::std::vec::Vec<_>>()).expect(\"wrong array length\")",
                        self.ty(e)?,
                        array_len(n)?,
                        self.nested(e, "x")?
                    ),
                    // The text it borrows through other borrows arrives as a
                    // top-level one does, borrowed for as long as the call,
                    // which no arena can keep.
                    TyKind::Ref(..) if *kind == RefKind::Shared && self.borrows_text(inner) => {
                        self.param(b, inner, v)?
                    }
                    _ => self.top(inner, v)?,
                };
                let t = b.temp(&value);
                if *kind == RefKind::Mut
                    && let Some(e) = crate::boundary::in_out_elem(self.cx, inner)
                {
                    b.outs.push(format!(
                        "{t}.iter().map(|x| {}).collect::<::std::vec::Vec<_>>()",
                        self.result(e, &self.copied(e, "x")?, true)?
                    ));
                } else if *kind == RefKind::Mut {
                    b.outs.push(self.result(inner, &t, false)?);
                }
                Ok(match (inner.kind(), kind) {
                    (TyKind::Slice(..), RefKind::Shared) => format!("&{t}[..]"),
                    (_, RefKind::Shared) => format!("&{t}"),
                    (_, RefKind::Mut) => format!("&mut {t}"),
                })
            }
            _ => self.top(t, v),
        }
    }

    /// The struct `r` (see [`Cx::holds_arguments`]) built of the binding
    /// class `v`, as the value of a `let`: what `format_args!` borrows lives
    /// as long as that binding does, and would not outlive a function.
    fn lent(&self, r: &TypeDeclRef, v: &str) -> Result<String, String> {
        let TypeDeclKind::Struct(fs) = &self.cx.k.type_decls[r.id].kind else {
            return Err(format!("type {}", self.cx.item_key(r.id)));
        };
        let s = self.fresh();
        let (lets, fields) = self.fields_to_rust(r.id, fs, &s)?;
        let rust = self.item_path(r.id)?;
        Ok(format!("{{ let {s} = {v}; {lets} {rust} {{ {fields} }} }}"))
    }

    /// Whether `t` is a `&str`, or a shared borrow of one through others.
    fn borrows_text(&self, t: &Ty) -> bool {
        match t.kind() {
            TyKind::Ref(_, inner, RefKind::Shared) => match inner.kind() {
                TyKind::Adt(r) => self.cx.adt(r) == Adt::Str,
                _ => self.borrows_text(inner),
            },
            _ => false,
        }
    }

    /// A top-level parameter by value: a `string` arrives as `&str`.
    fn top(&self, t: &Ty, v: &str) -> Result<String, String> {
        match t.kind() {
            TyKind::Scalar(ScalarTy::Char) => Ok(format!("crate::port_shim::char_of({v})")),
            TyKind::Adt(r) if self.cx.is_arguments(r) => {
                Ok(format!("::core::format_args!(\"{{}}\", {v})"))
            }
            _ => self.nested(t, v),
        }
    }

    /// A value nested in a container (or an owned top-level one).
    fn nested(&self, t: &Ty, v: &str) -> Result<String, String> {
        Ok(match t.kind() {
            _ if let Some(r) = self.cx.static_ref(t) => {
                let handle = self.handle(r).ok_or("a type without a handle")?;
                Self::static_ref(&Self::held(&handle, v))
            }
            TyKind::Ref(region, inner, RefKind::Shared) => match inner.kind() {
                TyKind::Adt(r) if self.cx.adt(r) == Adt::Str => {
                    if *region == Region::Static {
                        format!("crate::port_shim::static_str(&{v})")
                    } else {
                        format!("&**__arena.keep({v})")
                    }
                }
                TyKind::Adt(r) if let Some(path) = self.cx.os_text(r) => {
                    format!("&**__arena.keep({}::from(&*{v}))", owned_os_text(path))
                }
                TyKind::Slice(e, _) => format!(
                    "&**__arena.keep({v}.into_iter().map(|x| {}).collect::<::std::vec::Vec<_>>())",
                    self.nested(e, "x")?
                ),
                _ => format!("__arena.keep({})", self.nested(inner, v)?),
            },
            TyKind::Scalar(ScalarTy::Bool) => v.to_owned(),
            TyKind::Scalar(ScalarTy::Float(f)) => {
                format!("({v} as {})", scalar(ScalarTy::Float(*f)))
            }
            TyKind::Scalar(ScalarTy::Char) => format!("crate::port_shim::char_of(&{v})"),
            TyKind::Scalar(ScalarTy::Integer(i)) if crate::cx::ty_is_big(t) => format!(
                "<{}>::try_from({v}.to_i128().expect(\"integer out of range\")).expect(\"integer out of range\")",
                int(*i)
            ),
            TyKind::Scalar(ScalarTy::Integer(i)) => {
                format!(
                    "<{}>::try_from({v}).expect(\"integer out of range\")",
                    int(*i)
                )
            }
            // The text is kept for the call, and borrowed from where it is.
            TyKind::Adt(r) if self.cx.is_arguments(r) => {
                format!("::core::format_args!(\"{{}}\", *__arena.keep({v}))")
            }
            TyKind::Adt(r) => {
                if let Some(handle) = self.handle(r) {
                    return Ok(Self::take(&Self::held(&handle, v)));
                }
                let arg = |i: usize| &r.generics.types[charon_lib::ast::TypeVarId::new(i)];
                match self.cx.adt(r) {
                    Adt::Unit => "()".into(),
                    Adt::String => format!("::std::string::String::from({v})"),
                    Adt::Tuple => {
                        let n = r.generics.types.iter().count();
                        let t = self.fresh();
                        let names: Vec<String> = (0..n).map(|i| format!("{t}_{i}")).collect();
                        let parts = (0..n)
                            .map(|i| self.nested(arg(i), &names[i]))
                            .collect::<Result<Vec<_>, _>>()?;
                        format!(
                            "{{ let ({},) = {v}; ({},) }}",
                            names.join(", "),
                            parts.join(", ")
                        )
                    }
                    Adt::Vec => format!(
                        "{v}.into_iter().map(|x| {}).collect::<::std::vec::Vec<_>>()",
                        self.nested(arg(0), "x")?
                    ),
                    Adt::Option => format!("{v}.map(|x| {})", self.nested(arg(0), "x")?),
                    Adt::Box => match arg(0).kind() {
                        TyKind::Adt(s) if self.cx.adt(s) == Adt::Str => {
                            format!("::std::boxed::Box::<str>::from(&*{v})")
                        }
                        TyKind::Adt(s) if self.cx.os_text(s).is_some() => {
                            format!("{}.into()", self.nested(arg(0), v)?)
                        }
                        TyKind::Slice(e, _) => format!(
                            "{v}.into_iter().map(|x| {}).collect::<::std::boxed::Box<[_]>>()",
                            self.nested(e, "x")?
                        ),
                        _ => format!("::std::boxed::Box::new({})", self.nested(arg(0), v)?),
                    },
                    Adt::Shared => {
                        let owned = match arg(0).kind() {
                            TyKind::Adt(s) if self.cx.adt(s) == Adt::Str => format!("&*{v}"),
                            TyKind::Slice(e, _) => format!(
                                "{v}.into_iter().map(|x| {}).collect::<::std::vec::Vec<_>>()",
                                self.nested(e, "x")?
                            ),
                            _ => self.nested(arg(0), v)?,
                        };
                        format!("::core::convert::Into::into({owned})")
                    }
                    Adt::Foreign(k) if k == EXIT_CODE => format!(
                        "::std::process::ExitCode::from(<u8>::try_from({v}).expect(\"exit code out of range\"))"
                    ),
                    _ if let Some(path) = self.cx.os_text(r) => {
                        format!("{}::from(&*{v})", owned_os_text(path))
                    }
                    _ if let Some(t) = self.cx.cow_text(r) => {
                        let owned = match t.kind() {
                            TyKind::Adt(s) if self.cx.adt(s) == Adt::Str => {
                                format!("::std::string::String::from({v})")
                            }
                            _ => self.nested(t, v)?,
                        };
                        format!("::std::borrow::Cow::Owned({owned})")
                    }
                    _ if let Some(e) = self.cx.std_error(r) => match e {
                        StdError::Io => format!(
                            "{{ let __io = {v}; crate::port_shim::io_error(&__io.kind, &__io.message, __io.code) }}"
                        ),
                        StdError::ParseInt => {
                            format!("crate::port_shim::parse_int_error(&{v}.message)")
                        }
                        StdError::TryFromInt => {
                            format!("crate::port_shim::try_from_int_error({v}.too_small)")
                        }
                    },
                    _ if let Some((key, value)) = self.cx.std_entries(r) => {
                        let key = self.nested(key, "k")?;
                        let entry = match value {
                            Some(value) => {
                                format!("|(k, x)| ({key}, {})", self.nested(value, "x")?)
                            }
                            None => format!("|(k, _)| {key}"),
                        };
                        format!(
                            "{v}.into_iter().map({entry}).collect::<{}>()",
                            self.adt_ty(r)?
                        )
                    }
                    _ if let Some((bound, inclusive)) = self.cx.int_range(r) => {
                        let wide = if crate::cx::ty_is_big(bound) {
                            ".to_i128().expect(\"integer out of range\")"
                        } else {
                            " as i128"
                        };
                        let made = if inclusive {
                            "if __b <= __a { let mut __e = __t(__a)..=__t(__a); ::core::iter::Iterator::next(&mut __e); __e } else { __t(__a)..=__t(__b - 1) }"
                        } else {
                            "__t(__a)..__t(__b)"
                        };
                        format!(
                            "{{ let __r = {v}; let (__a, __b): (i128, i128) = (__r.start{wide}, __r.end{wide}); let __t = |n: i128| <{}>::try_from(n).expect(\"integer out of range\"); {made} }}",
                            self.ty(bound)?
                        )
                    }
                    _ if self.cx.is_ordering(r) => ordering(v, ORDERING.1, ORDERING.0),
                    _ if let Some(n) = self.cx.std_number(r) => {
                        let bits = self.nested(&std_number_ty(n, r), v)?;
                        match n {
                            StdNumber::NonZero => format!(
                                "::core::num::NonZero::new({bits}).expect(\"a zero in a `NonZero`\")"
                            ),
                            StdNumber::Ipv4 => format!("::core::net::Ipv4Addr::from_bits({bits})"),
                            StdNumber::Ipv6 => format!("::core::net::Ipv6Addr::from_bits({bits})"),
                        }
                    }
                    _ if let Some(t) = self.cx.time(r) => {
                        let f = match t {
                            Time::Duration => "duration",
                            Time::Instant => "instant",
                            Time::System => "system_time",
                        };
                        format!("crate::port_shim::{f}(&{v}._nanoseconds)")
                    }
                    _ if self.by_value.contains(&r.id) => self.to_rust(r, v)?,
                    other => return Err(format!("parameter type {other:?}")),
                }
            }
            _ => return Err(format!("parameter type {}", self.cx.ty_str(t))),
        })
    }

    /// The binding value of a copy of what `v`, a reference to a `t`, names.
    fn borrowed(&self, t: &Ty, v: &str, nested: bool) -> Result<String, String> {
        Ok(match t.kind() {
            TyKind::Adt(r) if self.cx.adt(r) == Adt::Str => text(v),
            TyKind::Adt(r) if self.cx.os_text(r).is_some() => {
                format!("crate::port_shim::os_text({v})")
            }
            TyKind::Slice(e, _) | TyKind::Array(e, ..) => format!(
                "{v}.iter().map(|x| {}).collect::<::std::vec::Vec<_>>()",
                self.result(e, &self.copied(e, "x")?, true)?
            ),
            _ => self.result(t, &self.copied(t, v)?, nested)?,
        })
    }

    /// The binding value of the Rust value `v` of type `t`.
    fn result(&self, t: &Ty, v: &str, nested: bool) -> Result<String, String> {
        Ok(match t.kind() {
            TyKind::Scalar(ScalarTy::Bool) => v.to_owned(),
            TyKind::Scalar(ScalarTy::Float(_)) => format!("({v} as f64)"),
            TyKind::Scalar(ScalarTy::Char) => text(&format!("{v}.to_string()")),
            TyKind::Scalar(ScalarTy::Integer(_)) if crate::cx::ty_is_big(t) => format!(
                "{TYPES}::BigInt::from_i128(<i128>::try_from({v}).expect(\"integer out of range\"))"
            ),
            TyKind::Scalar(ScalarTy::Integer(_)) => {
                format!("<i64>::try_from({v}).expect(\"integer out of range\")")
            }
            _ if let Some(r) = self.cx.static_ref(t) => {
                self.made(r, v, nested).ok_or("a type without a handle")?
            }
            TyKind::Ref(_, inner, RefKind::Shared) => self.borrowed(inner, v, nested)?,
            TyKind::Adt(r) => {
                if let Some(made) = self.made(r, v, nested) {
                    return Ok(made);
                }
                let arg = |i: usize| &r.generics.types[charon_lib::ast::TypeVarId::new(i)];
                match self.cx.adt(r) {
                    Adt::Unit => "()".into(),
                    Adt::String => text(v),
                    Adt::Tuple => {
                        let n = r.generics.types.iter().count();
                        let t = self.fresh();
                        let names: Vec<String> = (0..n).map(|i| format!("{t}_{i}")).collect();
                        let parts = (0..n)
                            .map(|i| self.result(arg(i), &names[i], nested))
                            .collect::<Result<Vec<_>, _>>()?;
                        format!(
                            "{{ let ({},) = {v}; ({},) }}",
                            names.join(", "),
                            parts.join(", ")
                        )
                    }
                    Adt::Vec => format!(
                        "{v}.into_iter().map(|x| {}).collect::<::std::vec::Vec<_>>()",
                        self.result(arg(0), "x", true)?
                    ),
                    Adt::Option => {
                        format!("{v}.map(|x| {})", self.result(arg(0), "x", nested)?)
                    }
                    Adt::Box => match arg(0).kind() {
                        TyKind::Adt(s) if self.cx.adt(s) == Adt::Str => text(&format!("&*{v}")),
                        TyKind::Adt(s) if self.cx.os_text(s).is_some() => {
                            format!("crate::port_shim::os_text(&*{v})")
                        }
                        TyKind::Slice(e, _) => format!(
                            "{v}.into_vec().into_iter().map(|x| {}).collect::<::std::vec::Vec<_>>()",
                            self.result(e, "x", true)?
                        ),
                        _ => self.result(arg(0), &format!("(*{v})"), nested)?,
                    },
                    Adt::Shared => self.borrowed(arg(0), &format!("(&*{v})"), nested)?,
                    // `ExitCode` hides its value; it compares equal to the
                    // code it was made from.
                    Adt::Foreign(k) if k == EXIT_CODE => format!(
                        "(0..=u8::MAX).find(|n| ::std::process::ExitCode::from(*n) == {v}).map(i64::from).expect(\"exit code out of range\")"
                    ),
                    _ if self.cx.os_text(r).is_some() => {
                        format!("crate::port_shim::os_text(&{v})")
                    }
                    _ if let Some(t) = self.cx.cow_text(r) => match t.kind() {
                        TyKind::Adt(s) if self.cx.adt(s) == Adt::Str => text(&format!("&*{v}")),
                        _ => format!("crate::port_shim::os_text(&*{v})"),
                    },
                    _ if let Some(e) = self.cx.std_error(r) => match e {
                        StdError::Io => {
                            format!("{{ let __io = {v}; crate::port_io::given(&__io) }}")
                        }
                        StdError::ParseInt => format!(
                            "{SUPPORT}::ParseIntError {{ message: {} }}",
                            text(&format!("::std::string::ToString::to_string(&{v})"))
                        ),
                        StdError::TryFromInt => format!(
                            "{SUPPORT}::TryFromIntError {{ too_small: {v} == crate::port_shim::try_from_int_error(true) }}"
                        ),
                    },
                    _ if let Some((key, value)) = self.cx.std_entries(r) => {
                        let key = self.result(key, "k", true)?;
                        let entry = match value {
                            Some(value) => {
                                format!("|(k, x)| ({key}, {})", self.result(value, "x", true)?)
                            }
                            None => format!("|k| ({key}, true)"),
                        };
                        format!("{v}.into_iter().map({entry}).collect::<::std::vec::Vec<_>>()")
                    }
                    _ if let Some((bound, inclusive)) = self.cx.int_range(r) => {
                        let wide =
                            "let __w = |n| <i128>::try_from(n).expect(\"integer out of range\");";
                        let ends = if inclusive {
                            "{ let __a = __w(*__r.start()); if __r.is_empty() { (__a, __a) } else { (__a, __w(*__r.end()) + 1) } }"
                        } else {
                            "(__w(__r.start), __w(__r.end))"
                        };
                        let (class, narrow) = if crate::cx::ty_is_big(bound) {
                            ("BigRange", "crate::port_bindings::BigInt::from_i128")
                        } else {
                            (
                                "Range",
                                "|n: i128| <i64>::try_from(n).expect(\"integer out of range\")",
                            )
                        };
                        format!(
                            "{{ let __r = {v}; {wide} let (__a, __b): (i128, i128) = {ends}; let __n = {narrow}; {SUPPORT}::{class} {{ start: __n(__a), end: __n(__b) }} }}"
                        )
                    }
                    _ if self.cx.is_ordering(r) => ordering(v, ORDERING.0, ORDERING.1),
                    _ if let Some(n) = self.cx.std_number(r) => {
                        let bits = match n {
                            StdNumber::NonZero => format!("{v}.get()"),
                            StdNumber::Ipv4 | StdNumber::Ipv6 => format!("{v}.to_bits()"),
                        };
                        self.result(&std_number_ty(n, r), &bits, true)?
                    }
                    _ if let Some(t) = self.cx.time(r) => {
                        let (class, f) = match t {
                            Time::Duration => ("Duration", "duration_ns"),
                            Time::Instant => ("Instant", "instant_ns"),
                            Time::System => ("Instant", "system_time_ns"),
                        };
                        format!(
                            "{TYPES}::baml::time::{class} {{ _nanoseconds: crate::port_shim::{f}({v}) }}"
                        )
                    }
                    Adt::Foreign(_) if self.cx.conventions.lists.contains(&r.id) => {
                        let item = self.cx.leaf_item(r).ok_or("an iterator's item")?;
                        format!(
                            "{v}.map(|x| {}).collect::<::std::vec::Vec<_>>()",
                            self.result(&item, "x", true)?
                        )
                    }
                    _ if self.by_value.contains(&r.id) => self.to_binding(r, v)?,
                    other => return Err(format!("result type {other:?}")),
                }
            }
            _ => return Err(format!("result type {}", self.cx.ty_str(t))),
        })
    }
}

impl Gen<'_, '_> {
    /// The body of an accessor of the handle `t`, which arrives as `__p0`;
    /// a format's `alternate` flag arrives as `__p1`.
    fn accessor(&self, t: &TypeInst, a: &Access) -> Result<String, String> {
        let guard = "let __g = __p0.0.lock().expect(\"handle poisoned\");\nlet __h = __g.as_ref().expect(\"handle was moved\");";
        let guard = if self.cx.conventions.static_refs.contains(&t.id) {
            guard.replace("let __h = ", "let __h = *")
        } else {
            guard.to_owned()
        };
        if let Access::Fmt { debug } = a {
            let (alternate, plain) = if *debug {
                ("{:#?}", "{:?}")
            } else {
                ("{:#}", "{}")
            };
            let guard = if self.cx.rust_types.borrow().contains_key(t) {
                guard
            } else {
                let of = crate::emit::plain_ty(self.cx, t.id);
                format!("let __h = &{};", self.top(&of, "__p0")?)
            };
            return Ok(format!(
                "{guard}\nlet __f = if __p1 {{ ::std::format!(\"{alternate}\", __h) }} else {{ ::std::format!(\"{plain}\", __h) }};\n{}",
                text("__f")
            ));
        }
        if *a == Access::Drop {
            let held = "__p0.0.lock().expect(\"handle poisoned\").take()";
            return Ok(format!("::core::mem::drop({held});"));
        }
        let path = self.item_path(t.id)?;
        let decl = &self.cx.k.type_decls[t.id];
        let variant = |v: VariantId| -> Result<(String, &Vec<Field>), String> {
            let TypeDeclKind::Enum(vs) = &decl.kind else {
                return Err("a variant of a struct".into());
            };
            let var = vs.get(v).ok_or("no such variant")?;
            Ok((format!("{path}::{}", ident(&var.name)), &var.fields.raw))
        };
        let field = |v: Option<VariantId>, f: FieldId| -> Result<(String, Ty), String> {
            let fields = match v {
                Some(v) => variant(v)?.1,
                None => match &decl.kind {
                    TypeDeclKind::Struct(fs) => &fs.raw,
                    _ => return Err("a field of an enum outside a variant".into()),
                },
            };
            let fd = fields.get(f.index()).ok_or("no such field")?;
            let ty =
                crate::boundary::accessor_field(self.cx, t, v, f, &[]).ok_or("no field type")?;
            Ok((rust_field(fd, f), ty))
        };
        // A one-variant enum makes the `_` arm of `pick` unreachable.
        let allow = |v: &Option<VariantId>| {
            if v.is_some() {
                "#[allow(unreachable_patterns)]\n"
            } else {
                ""
            }
        };
        // `Pattern { field: x, .. }` names tuple fields by index too.
        let pick = |v: VariantId, name: &str, value: &str, then: &str| -> Result<String, String> {
            Ok(format!(
                "match {value} {{ {} {{ {name}: __x, .. }} => {then}, _ => ::core::unreachable!(\"another variant\") }}",
                variant(v)?.0
            ))
        };
        Ok(match a {
            Access::Fmt { .. } | Access::Drop => unreachable!("written above"),
            Access::Tag => {
                let TypeDeclKind::Enum(vs) = &decl.kind else {
                    return Err("the tag of a struct".into());
                };
                let arms: Vec<String> = vs
                    .iter()
                    .enumerate()
                    .map(|(i, var)| format!("{path}::{} {{ .. }} => {i}i64,", ident(&var.name)))
                    .collect();
                format!("{guard}\nmatch __h {{ {} }}", arms.join(" "))
            }
            Access::Read(v, f, rest) => {
                let (name, mut ty) = field(*v, *f)?;
                let mut inside = String::new();
                for f in rest {
                    let (_, r) = self.cx.adt_of(&ty).ok_or("a field of no struct")?;
                    let decl = crate::boundary::decl_field(self.cx, r.id, None, *f);
                    let _ = write!(inside, ".{}", rust_field(decl.ok_or("no such field")?, *f));
                    ty = crate::inst::instantiate(
                        decl.ok_or("no such field")?.ty.clone(),
                        &r.generics,
                    );
                }
                let copied = |x: &str| self.copied(&ty, &format!("(&{x}{inside})"));
                let value = match v {
                    None => copied(&format!("__h.{name}"))?,
                    Some(v) => pick(*v, &name, "__h", &copied("__x")?)?,
                };
                format!(
                    "{guard}\n{}let __r: {} = {value};\n{}",
                    allow(v),
                    self.ty(&ty)?,
                    self.result(&ty, "__r", false)?
                )
            }
            Access::Make(v) => {
                let fields = match (&decl.kind, v) {
                    (TypeDeclKind::Struct(fs), None) => &fs.raw,
                    (_, Some(v)) => variant(*v)?.1,
                    _ => return Err("an enum of no variant".into()),
                };
                let path = match v {
                    Some(v) => variant(*v)?.0,
                    None => path,
                };
                let mut b = Body::default();
                let tys = crate::boundary::made_fields(self.cx, t, *v).ok_or("no field types")?;
                let given = fields
                    .iter()
                    .zip(&tys)
                    .enumerate()
                    .map(|(i, (f, (_, t)))| {
                        let value = self.param(&mut b, t, &format!("__p{i}"))?;
                        Ok(format!("{}: {value}", rust_field(f, FieldId::new(i))))
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                let made = format!("{path} {{ {} }}", given.join(", "));
                let handle = self.result(&crate::emit::held_ty(self.cx, t), &made, false)?;
                b.ending_in(handle)
            }
            Access::Take(v, f) => {
                let (name, ty) = field(*v, *f)?;
                let whole = Self::take("__p0");
                let value = match v {
                    None => format!("{whole}.{name}"),
                    Some(v) => pick(*v, &name, &whole, "__x")?,
                };
                format!(
                    "{}let __r: {} = {value};\n{}",
                    allow(v),
                    self.ty(&ty)?,
                    self.result(&ty, "__r", false)?
                )
            }
        })
    }

    /// An owned copy of what the reference `v` points at, a value of type
    /// `t`. A plain type without a `Clone` is copied field by field.
    fn copied(&self, t: &Ty, v: &str) -> Result<String, String> {
        if crate::boundary::can_clone(self.cx, t) {
            return Ok(format!("::core::clone::Clone::clone({v})"));
        }
        let TyKind::Adt(r) = t.kind() else {
            return Err(format!("copy of type {}", self.cx.ty_str(t)));
        };
        let arg = |i: usize| &r.generics.types[charon_lib::ast::TypeVarId::new(i)];
        Ok(match self.cx.adt(r) {
            Adt::Tuple => {
                let s = self.fresh();
                let n = r.generics.types.iter().count();
                let names: Vec<String> = (0..n).map(|i| format!("{s}_{i}")).collect();
                let parts = (0..n)
                    .map(|i| self.copied(arg(i), &names[i]))
                    .collect::<Result<Vec<_>, _>>()?;
                format!(
                    "{{ let ({},) = {v}; ({},) }}",
                    names.join(", "),
                    parts.join(", ")
                )
            }
            Adt::Vec => format!(
                "{v}.iter().map(|x| {}).collect::<::std::vec::Vec<_>>()",
                self.copied(arg(0), "x")?
            ),
            Adt::Option => format!("{v}.as_ref().map(|x| {})", self.copied(arg(0), "x")?),
            Adt::Box => format!(
                "::std::boxed::Box::new({})",
                self.copied(arg(0), &format!("(&**{v})"))?
            ),
            Adt::Shared => format!("::core::clone::Clone::clone({v})"),
            _ if let Some(e) = self.cx.std_error(r) => match e {
                StdError::Io => format!(
                    "crate::port_shim::io_error(&::std::format!(\"{{:?}}\", {v}.kind()), &::std::string::ToString::to_string({v}), {v}.raw_os_error().map(Into::into))"
                ),
                StdError::ParseInt | StdError::TryFromInt => {
                    format!("::core::clone::Clone::clone({v})")
                }
            },
            _ if self.by_value.contains(&r.id) => self.copy(r, v)?,
            other => return Err(format!("copy of type {other:?}")),
        })
    }

    /// A copy of `v`, a reference to a value of the by-value type `r`.
    fn copy(&self, r: &TypeDeclRef, v: &str) -> Result<String, String> {
        self.conversion("copy", r.id, v, || {
            let rust = self.item_path(r.id)?;
            let fields = |path: &str, fs: &charon_lib::ast::IndexVec<FieldId, Field>| {
                let s = self.fresh();
                let mut pat = vec![];
                let mut made = vec![];
                for (i, f) in fs.iter_enumerated() {
                    let (local, name) = (format!("{s}_{}", i.index()), rust_field(f, i));
                    made.push(format!("{name}: {}", self.copied(&f.ty, &local)?));
                    pat.push(format!("{name}: {local}"));
                }
                Ok::<_, String>(format!(
                    "{path} {{ {} }} => {path} {{ {} }}",
                    pat.join(", "),
                    made.join(", ")
                ))
            };
            let arms = match &self.cx.k.type_decls[r.id].kind {
                TypeDeclKind::Struct(fs) => vec![fields(&rust, fs)?],
                TypeDeclKind::Enum(vs) => vs
                    .iter()
                    .map(|v| fields(&format!("{rust}::{}", ident(&v.name)), &v.fields))
                    .collect::<Result<_, _>>()?,
                _ => return Err(format!("copy of type {}", self.cx.item_key(r.id))),
            };
            Ok((
                if self.has_lifetimes(r.id) {
                    let args: Vec<&str> = r.generics.regions.iter().map(|_| "'a").collect();
                    let rust = format!("{rust}<{}>", args.join(", "));
                    format!("<'a>(v: &{rust}) -> {rust}")
                } else {
                    format!("(v: &{rust}) -> {rust}")
                },
                format!("match v {{ {} }}", arms.join(", ")),
            ))
        })
    }

    /// A call that converts `v`, a value of the plain type `id`. `make` gives
    /// the signature and body of the function it calls, which has to be one
    /// of its own as the type may hold itself.
    fn conversion(
        &self,
        kind: &str,
        id: TypeDeclId,
        v: &str,
        make: impl FnOnce() -> Result<(String, String), String>,
    ) -> Result<String, String> {
        let name = format!("{kind}_{}_{}", self.cx.type_name(id), id.index());
        let outer = self.conversions.borrow().clone();
        if !outer.contains_key(&name) {
            self.conversions
                .borrow_mut()
                .insert(name.clone(), (id, String::new()));
            match make() {
                Ok((signature, body)) => {
                    let f = format!("pub fn {name}{signature} {{ {body} }}");
                    self.conversions.borrow_mut().insert(name.clone(), (id, f));
                }
                // What was made since may call this one.
                Err(why) => {
                    *self.conversions.borrow_mut() = outer;
                    return Err(why);
                }
            }
        }
        if kind == "to_rust" && self.has_lifetimes(id) {
            return Ok(format!("crate::port_types::{name}({v}, __arena)"));
        }
        Ok(format!("crate::port_types::{name}({v})"))
    }

    /// The function that converts the one variant `v` of `id`. It is apart
    /// from the one for every variant, whose type parameter rustc would take
    /// for the type of a value inside this one.
    fn variant_conversion(
        &self,
        kind: &str,
        id: TypeDeclId,
        v: &Variant,
        signature: &str,
        body: &str,
    ) -> String {
        let name = format!("{kind}_{}_{}_{}", self.cx.type_name(id), id.index(), v.name);
        let f = format!("pub fn {name}{signature} {{ {body} }}");
        self.conversions.borrow_mut().insert(name.clone(), (id, f));
        name
    }

    fn has_lifetimes(&self, id: TypeDeclId) -> bool {
        !self.cx.k.type_decls[id].generics.regions.is_empty()
    }

    /// The signature of the function that makes a Rust value of `r` from
    /// `from`, with the copies it borrows kept in an arena.
    fn to_rust_signature(
        &self,
        r: &TypeDeclRef,
        params: &str,
        from: &str,
    ) -> Result<String, String> {
        let rust = self.item_path(r.id)?;
        if !self.has_lifetimes(r.id) {
            let params = if params.is_empty() {
                String::new()
            } else {
                format!("<{params}>")
            };
            return Ok(format!("{params}({from}) -> {rust}"));
        }
        let args: Vec<&str> = r.generics.regions.iter().map(|_| "'a").collect();
        Ok(format!(
            "<'a, {params}>({from}, __arena: &'a crate::port_shim::Arena) -> {rust}<{}>",
            args.join(", ")
        ))
    }

    fn fresh(&self) -> String {
        let n = self.fresh.get();
        self.fresh.set(n + 1);
        format!("__s{n}")
    }

    /// The binding type of the BAML class, enum or union `name`, declared in
    /// the namespace of `id`.
    fn binding_path(&self, id: TypeDeclId, name: &str) -> String {
        let path: Vec<String> = self
            .cx
            .ns_of(id)
            .iter()
            .map(String::as_str)
            .chain([name])
            .map(baml_codegen::escape)
            .collect();
        let path = path.iter().map(|s| ident(s)).collect::<Vec<_>>();
        format!("{TYPES}::root::{}", path.join("::"))
    }

    /// The struct of the class of variant `v` of `id`, or of `id`.
    fn binding_class(&self, id: TypeDeclId, v: Option<&Variant>) -> String {
        let name = self.cx.type_name(id);
        let class = match v {
            Some(v) => format!("{name}_{}", v.name),
            None => name,
        };
        self.binding_path(id, &class)
    }

    /// `v`, the field of type `t` of the class of `owner`, with what its
    /// struct boxes in a box or, unless `boxes`, out of it.
    fn reboxed(&self, owner: TypeDeclId, t: &Ty, v: &str, boxes: bool) -> String {
        let TyKind::Adt(r) = t.kind() else {
            return v.to_owned();
        };
        if !reaches(self.cx, owner, t) {
            return v.to_owned();
        }
        let args = &r.generics.types;
        match self.cx.adt(r) {
            Adt::Box | Adt::Shared => self.reboxed(owner, &args[TypeVarId::new(0)], v, boxes),
            Adt::Option => {
                let some = self.reboxed(owner, &args[TypeVarId::new(0)], "x", boxes);
                format!("{v}.map(|x| {some})")
            }
            Adt::Tuple => {
                let s = self.fresh();
                let parts = args.iter().enumerate();
                let parts = parts.map(|(i, t)| self.reboxed(owner, t, &format!("{s}.{i}"), boxes));
                let parts = parts.collect::<Vec<_>>().join(", ");
                format!("{{ let {s} = {v}; ({parts},) }}")
            }
            _ if boxes => format!("::std::boxed::Box::new({v})"),
            _ => format!("*{v}"),
        }
    }

    /// The Rust value of the by-value type `r` built from its binding `v`.
    fn to_rust(&self, r: &TypeDeclRef, v: &str) -> Result<String, String> {
        if self.cx.holds_arguments(r.id) {
            return Err(format!(
                "{} holds `fmt::Arguments`, and is not a parameter",
                self.cx.item_key(r.id)
            ));
        }
        self.conversion("to_rust", r.id, v, || {
            let rust = self.item_path(r.id)?;
            let s = "v";
            Ok(match &self.cx.k.type_decls[r.id].kind {
                TypeDeclKind::Struct(fs) => {
                    let (lets, fields) = self.fields_to_rust(r.id, fs, s)?;
                    (
                        self.to_rust_signature(
                            r,
                            "",
                            &format!("{s}: {}", self.binding_class(r.id, None)),
                        )?,
                        format!("{lets} {rust} {{ {fields} }}"),
                    )
                }
                TypeDeclKind::Enum(vs) if vs.iter().all(|v| v.fields.is_empty()) => {
                    let e = self.binding_path(r.id, &self.cx.type_name(r.id));
                    let arms: Vec<String> = vs
                        .iter()
                        .map(|v| {
                            format!(
                                "{e}::{} => {rust}::{}",
                                binding_ident(&v.name),
                                ident(&v.name)
                            )
                        })
                        .collect();
                    (
                        format!("({s}: {e}) -> {rust}"),
                        format!("match {s} {{ {} }}", arms.join(", ")),
                    )
                }
                TypeDeclKind::Enum(vs) if vs.len() == 1 => {
                    let v0 = vs.iter().next().expect("one variant");
                    let (lets, fields) = self.fields_to_rust(r.id, &v0.fields, s)?;
                    (
                        self.to_rust_signature(
                            r,
                            "",
                            &format!("{s}: {}", self.binding_class(r.id, Some(v0))),
                        )?,
                        format!("{lets} {rust}::{} {{ {fields} }}", ident(&v0.name)),
                    )
                }
                TypeDeclKind::Enum(vs) => {
                    // Each member of the union is tried in turn, and an
                    // unmatched one comes back as the union.
                    let mut tries = String::new();
                    for var in vs {
                        let class = self.binding_class(r.id, Some(var));
                        let (lets, fields) = self.fields_to_rust(r.id, &var.fields, s)?;
                        let signature = self.to_rust_signature(r, "", &format!("{s}: {class}"))?;
                        let made = format!("{lets} {rust}::{} {{ {fields} }}", ident(&var.name));
                        let name = self.variant_conversion("to_rust", r.id, var, &signature, &made);
                        let arena = if self.has_lifetimes(r.id) {
                            ", __arena"
                        } else {
                            ""
                        };
                        let _ = write!(
                            tries,
                            "let u = match crate::port_own::Member::<{class}>::member(u) {{ ::core::result::Result::Ok({s}) => return {name}({s}{arena}), ::core::result::Result::Err(u) => u }};",
                        );
                    }
                    // A union with others has an enum of its own.
                    let members = vs.iter().map(|v| {
                        let class = self.binding_class(r.id, Some(v));
                        format!("crate::port_own::Member<{class}>")
                    });
                    let members = members.collect::<Vec<_>>().join(" + ");
                    (
                        format!(
                            "{} where U: {members}",
                            self.to_rust_signature(r, "U", "u: U")?
                        ),
                        format!(
                            "{tries} let _ = u; ::core::unreachable!(\"every member of the union has a variant\")"
                        ),
                    )
                }
                _ => return Err(format!("type {}", self.cx.item_key(r.id))),
            })
        })
    }

    /// The fields of a struct or variant built from the binding class `s`:
    /// statements that move each field out, and the Rust field list.
    fn fields_to_rust(
        &self,
        owner: TypeDeclId,
        fs: &charon_lib::ast::IndexVec<FieldId, Field>,
        s: &str,
    ) -> Result<(String, String), String> {
        let mut lets = String::new();
        let mut fields = vec![];
        for (i, f) in fs.iter_enumerated() {
            let local = format!("{s}_{}", i.index());
            let name = crate::cx::positional_or_named(f, i);
            let value = self.reboxed(
                owner,
                &f.ty,
                &format!("{s}.{}", binding_ident(&name)),
                false,
            );
            let _ = write!(lets, "let {local} = {value};");
            fields.push(format!(
                "{}: {}",
                rust_field(f, i),
                self.nested(&f.ty, &local)?
            ));
        }
        Ok((lets, fields.join(", ")))
    }

    /// The binding of the Rust value `v` of the by-value type `r`.
    fn to_binding(&self, r: &TypeDeclRef, v: &str) -> Result<String, String> {
        self.conversion("to_binding", r.id, v, || {
            let rust = self.item_path(r.id)?;
            Ok(match &self.cx.k.type_decls[r.id].kind {
                TypeDeclKind::Struct(fs) => {
                    let (pat, fields) = self.fields_to_binding(r.id, fs)?;
                    let class = self.binding_class(r.id, None);
                    (
                        format!("(v: {}) -> {class}", self.adt_ty(r)?),
                        format!("let {rust} {{ {pat} }} = v; {class} {{ {fields} }}"),
                    )
                }
                TypeDeclKind::Enum(vs) if vs.iter().all(|v| v.fields.is_empty()) => {
                    let e = self.binding_path(r.id, &self.cx.type_name(r.id));
                    let arms: Vec<String> = vs
                        .iter()
                        .map(|v| {
                            format!(
                                "{rust}::{} => {e}::{}",
                                ident(&v.name),
                                binding_ident(&v.name)
                            )
                        })
                        .collect();
                    (
                        format!("(v: {rust}) -> {e}"),
                        format!("match v {{ {} }}", arms.join(", ")),
                    )
                }
                TypeDeclKind::Enum(vs) => {
                    let classes = vs.iter().map(|v| self.binding_class(r.id, Some(v)));
                    let classes: Vec<String> = classes.collect();
                    // A one-variant enum ports to its variant's class alone.
                    let rust = self.adt_ty(r)?;
                    let signature = if let [class] = classes.as_slice() {
                        format!("(v: {rust}) -> {class}")
                    } else {
                        let from = classes
                            .iter()
                            .map(|c| format!("crate::port_own::Member<{c}>"))
                            .collect::<Vec<_>>();
                        format!("<U: {}>(v: {rust}) -> U", from.join(" + "))
                    };
                    let member = |made: &str, class: &str| {
                        if classes.len() == 1 {
                            made.to_owned()
                        } else {
                            format!("crate::port_own::Member::<{class}>::of({made})")
                        }
                    };
                    (signature, self.variants_to_binding(r.id, vs, member)?)
                }
                _ => return Err(format!("type {}", self.cx.item_key(r.id))),
            })
        })
    }

    /// What `v`, an `id` with the variants `vs`, makes of the class of its
    /// variant, which `given` turns into what is asked for.
    fn variants_to_binding(
        &self,
        id: TypeDeclId,
        vs: &charon_lib::ast::IndexVec<VariantId, Variant>,
        given: impl Fn(&str, &str) -> String,
    ) -> Result<String, String> {
        let rust = self.item_path(id)?;
        let mut arms = vec![];
        for var in vs {
            let class = self.binding_class(id, Some(var));
            let (pat, fields) = self.fields_to_binding(id, &var.fields)?;
            let locals: Vec<&str> = pat
                .split(", ")
                .filter_map(|f| f.split_once(": ").map(|(_, local)| local))
                .collect();
            let params = locals
                .iter()
                .zip(&var.fields)
                .map(|(local, f)| Ok(format!("{local}: {}", self.ty(&f.ty)?)))
                .collect::<Result<Vec<_>, String>>()?;
            let signature = format!("({}) -> {class}", params.join(", "));
            let made = format!("{class} {{ {fields} }}");
            let name = self.variant_conversion("to_binding", id, var, &signature, &made);
            let made = given(&format!("{name}({})", locals.join(", ")), &class);
            arms.push(format!(
                "{rust}::{} {{ {pat} }} => {made}",
                ident(&var.name)
            ));
        }
        Ok(format!("match v {{ {} }}", arms.join(", ")))
    }

    /// A pattern that binds each field of a struct or variant, and the
    /// binding class's field list built from them.
    fn fields_to_binding(
        &self,
        owner: TypeDeclId,
        fs: &charon_lib::ast::IndexVec<FieldId, Field>,
    ) -> Result<(String, String), String> {
        let s = self.fresh();
        let mut pat = vec![];
        let mut fields = vec![];
        for (i, f) in fs.iter_enumerated() {
            let local = format!("{s}_{}", i.index());
            pat.push(format!("{}: {local}", rust_field(f, i)));
            let name = crate::cx::positional_or_named(f, i);
            let made = self.result(&f.ty, &local, true)?;
            let made = self.reboxed(owner, &f.ty, &made, true);
            fields.push(format!("{}: {made}", binding_ident(&name)));
        }
        Ok((pat.join(", "), fields.join(", ")))
    }
}

/// A field of a Rust struct or variant, as a struct expression or pattern
/// names it: `0` for a positional one.
fn rust_field(f: &Field, i: FieldId) -> String {
    if f.is_positional || f.name.is_empty() {
        i.index().to_string()
    } else {
        ident(&f.name)
    }
}

/// The identifier a binding has for a BAML field or variant.
fn binding_ident(name: &str) -> String {
    ident(&baml_codegen::escape(name))
}

/// The signature of an outline in `krate`. One that returns references
/// gives every reference the same lifetime, as the function they come from
/// had its own.
fn outline_signature(s: &str, krate: &str) -> Result<String, String> {
    struct Named(bool);
    impl syn::visit_mut::VisitMut for Named {
        fn visit_type_reference_mut(&mut self, r: &mut syn::TypeReference) {
            self.0 = true;
            r.lifetime
                .get_or_insert_with(|| syn::parse_quote!('outlined));
            syn::visit_mut::visit_type_reference_mut(self, r);
        }
        fn visit_lifetime_mut(&mut self, l: &mut syn::Lifetime) {
            if l.ident == "_" {
                self.0 = true;
                *l = syn::parse_quote!('outlined);
            }
        }
    }
    let syn::Item::Fn(mut f) = inside_crate(&format!("{s} {{}}"), krate)? else {
        return Err(format!("not a function: {s}"));
    };
    let mut named = Named(false);
    syn::visit_mut::VisitMut::visit_return_type_mut(&mut named, &mut f.sig.output);
    if named.0 {
        syn::visit_mut::VisitMut::visit_signature_mut(&mut named, &mut f.sig);
        f.sig.generics.params.push(syn::parse_quote!('outlined));
    }
    let (vis, sig) = (&f.vis, &f.sig);
    Ok(quote::quote!(#vis #sig).to_string())
}

/// An item with the paths into `krate` as code in it names them: `::krate::a`
/// is `crate::a` there.
fn inside_crate(item: &str, krate: &str) -> Result<syn::Item, String> {
    struct Own<'k>(&'k str);
    impl syn::visit_mut::VisitMut for Own<'_> {
        fn visit_path_mut(&mut self, p: &mut syn::Path) {
            if p.leading_colon.is_some() && p.segments.first().is_some_and(|s| s.ident == self.0) {
                p.leading_colon = None;
                p.segments[0].ident = quote::format_ident!("crate");
            }
            syn::visit_mut::visit_path_mut(self, p);
        }
    }
    let mut item: syn::Item = syn::parse_str(item).map_err(|e| e.to_string())?;
    syn::visit_mut::VisitMut::visit_item_mut(&mut Own(krate), &mut item);
    Ok(item)
}

/// The source path of `id`, without Charon's disambiguators (`f#1`).
/// Whether `id` is compiled only for tests, so that the native build has
/// none of it.
pub(crate) fn test_only(cx: &Cx, sources: &Sources, id: impl Into<ItemId>) -> bool {
    let id = id.into();
    let path = source_path(cx, id);
    let krate = path.split("::").next().unwrap_or_default();
    let harness_only = |f: FunDeclId| {
        sources.is_tested(krate)
            && crate::emit::is_test(&cx.k.fun_decls[f])
            && !sources.has_test(&path)
    };
    sources.is_test_only(&path) || matches!(id, ItemId::Fun(f) if harness_only(f))
}

pub(crate) fn source_path(cx: &Cx, id: impl Into<ItemId>) -> String {
    cx.k.item_name(id)
        .elems()
        .map(|e| match e {
            PathElem::Ident(s, _) => s.to_string(),
            _ => String::new(),
        })
        .collect::<Vec<_>>()
        .join("::")
}

/// The module of a port's crate that has its handles.
pub(crate) const HANDLES: &str = "port_handles";

/// The classes of `support/std.baml`, in the types crate.
pub(crate) const SUPPORT: &str = "crate::port_bindings::root::rstd";

/// The BAML string of the text `v`, a `&str` or a `String`.
fn text(v: &str) -> String {
    format!("{TYPES}::BamlStr::from({v})")
}

const EXIT_CODE: &str = "std::process::ExitCode";

/// `cmp::Ordering`, and the enum a binding has for `baml.ops.Ordering`.
const ORDERING: (&str, &str) = (
    "::core::cmp::Ordering",
    "crate::port_bindings::baml::ops::Ordering",
);

/// The ordering `v` of the enum `from`, as one of the enum `to`.
fn ordering(v: &str, from: &str, to: &str) -> String {
    let arm = |name: &str| format!("{from}::{name} => {to}::{name}");
    let arms = ["Less", "Equal", "Greater"].map(arm).join(", ");
    format!("match {v} {{ {arms} }}")
}

/// What runs the future of an `async fn` kept in Rust to its end, on the
/// thread that calls it: a tokio runtime of the shim's own when the port has
/// tokio, whose reactor and timers such a future can need, and else the
/// thread alone, which sleeps until the future wakes it.
pub(crate) const BLOCK_ON_TOKIO: &str = r#"
#[doc(hidden)]
pub mod port_futures {
    pub fn block_on<F: ::core::future::Future>(future: F) -> F::Output {
        static RUNTIME: ::std::sync::OnceLock<::tokio::runtime::Runtime> =
            ::std::sync::OnceLock::new();
        let runtime = RUNTIME.get_or_init(|| {
            ::tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .expect("a tokio runtime")
        });
        runtime.block_on(future)
    }
}
"#;

pub(crate) const BLOCK_ON: &str = r#"
#[doc(hidden)]
pub mod port_futures {
    use ::std::sync::Arc;
    use ::std::task::{Context, Poll, Wake, Waker};
    use ::std::thread::{self, Thread};

    struct Unpark(Thread);

    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }

    pub fn block_on<F: ::core::future::Future>(future: F) -> F::Output {
        let waker = Waker::from(Arc::new(Unpark(thread::current())));
        let mut cx = Context::from_waker(&waker);
        let mut future = ::core::pin::pin!(future);
        loop {
            if let Poll::Ready(value) = future.as_mut().poll(&mut cx) {
                return value;
            }
            thread::park();
        }
    }
}
"#;

/// What gives BAML an `io::Error`, for a port that has a class for them.
pub(crate) const IO_ERRORS: &str = r#"
#[doc(hidden)]
pub mod port_io {
    use crate::port_bindings::root::rstd::IoError;

    /// `e` as `port_shim::io_error` takes it.
    pub fn given(e: &::std::io::Error) -> IoError {
        IoError {
            kind: ::std::format!("{:?}", e.kind()).into(),
            message: e.to_string().into(),
            code: e.raw_os_error().map(Into::into),
        }
    }
}
"#;

/// The prelude every filled crate gets.
pub(crate) const PRELUDE: &str = r#"
#[doc(hidden)]
pub mod port_shim {
    /// The one `char` in `s`; BAML has no `char`, so it crosses as a string.
    pub fn char_of(s: &str) -> char {
        let mut cs = s.chars();
        match (cs.next(), cs.next()) {
            (Some(c), None) => c,
            _ => panic!("expected a single character, got {s:?}"),
        }
    }

    /// What can hold the handle `H`: the signature of a binding names it, and
    /// anything else has it as an object.
    pub trait Held<H> {
        fn held(&self) -> ::std::sync::Arc<H>;
    }

    impl<H> Held<H> for ::std::sync::Arc<H> {
        fn held(&self) -> ::std::sync::Arc<H> {
            ::std::sync::Arc::clone(self)
        }
    }

    impl<H: Send + Sync + 'static> Held<H> for crate::port_bindings::RustObject {
        fn held(&self) -> ::std::sync::Arc<H> {
            self.get().expect("an object of another class")
        }
    }

    impl<H, T: Held<H> + ?Sized> Held<H> for &T {
        fn held(&self) -> ::std::sync::Arc<H> {
            (**self).held()
        }
    }

    pub fn held<H>(v: &impl Held<H>) -> ::std::sync::Arc<H> {
        v.held()
    }

    /// Keeps what a call borrows until it ends.
    #[derive(Default)]
    pub struct Arena {
        value: ::std::cell::OnceCell<::std::boxed::Box<dyn ::std::any::Any>>,
        next: ::std::cell::OnceCell<::std::boxed::Box<Arena>>,
    }

    impl Arena {
        pub fn keep<T: 'static>(&self, value: T) -> &T {
            let mut at = self;
            while at.value.get().is_some() {
                at = at.next.get_or_init(::std::default::Default::default);
            }
            at.value
                .get_or_init(|| ::std::boxed::Box::new(value))
                .downcast_ref()
                .expect("the value just kept")
        }
    }

    /// `s` for a callee that keeps it: Rust code passes it a literal, of
    /// which there are only so many, so each is kept once.
    pub fn static_str(s: &str) -> &'static str {
        static KEPT: ::std::sync::Mutex<::std::collections::BTreeSet<&'static str>> =
            ::std::sync::Mutex::new(::std::collections::BTreeSet::new());
        let mut kept = KEPT.lock().expect("poisoned");
        if let Some(s) = kept.get(s) {
            return s;
        }
        let s: &'static str = ::std::boxed::Box::leak(s.into());
        kept.insert(s);
        s
    }

    /// The `ParseIntError` that displays as `message`.
    pub fn parse_int_error(message: &str) -> ::core::num::ParseIntError {
        ["", "x", "256", "-129"]
            .iter()
            .filter_map(|s| s.parse::<i8>().err())
            .find(|e| ::std::string::ToString::to_string(e) == message)
            .unwrap_or_else(|| panic!("no integer fails to parse with {message:?}"))
    }

    pub fn try_from_int_error(too_small: bool) -> ::core::num::TryFromIntError {
        u8::try_from(if too_small { -1 } else { 256 }).expect_err("neither is a `u8`")
    }

    /// The `io::Error` BAML holds as its code, or the name of its kind and its
    /// message when it has none.
    /// An unstable kind, which has no name here, becomes `Other`.
    pub fn io_error(kind: &str, message: &str, code: Option<i64>) -> ::std::io::Error {
        if let Some(code) = code.and_then(|c| i32::try_from(c).ok()) {
            return ::std::io::Error::from_raw_os_error(code);
        }
        use ::std::io::ErrorKind as K;
        const KINDS: &[K] = &[
            K::AddrInUse, K::AddrNotAvailable, K::AlreadyExists, K::ArgumentListTooLong,
            K::BrokenPipe, K::ConnectionAborted, K::ConnectionRefused, K::ConnectionReset,
            K::CrossesDevices, K::Deadlock, K::DirectoryNotEmpty, K::ExecutableFileBusy,
            K::FileTooLarge, K::HostUnreachable, K::Interrupted, K::InvalidData,
            K::InvalidFilename, K::InvalidInput, K::IsADirectory, K::NetworkDown,
            K::NetworkUnreachable, K::NotADirectory, K::NotConnected, K::NotFound,
            K::NotSeekable, K::OutOfMemory, K::PermissionDenied, K::QuotaExceeded,
            K::ReadOnlyFilesystem, K::ResourceBusy, K::StaleNetworkFileHandle, K::StorageFull,
            K::TimedOut, K::TooManyLinks, K::UnexpectedEof, K::Unsupported, K::WouldBlock,
            K::WriteZero,
        ];
        let kind = KINDS
            .iter()
            .find(|k| ::std::format!("{k:?}") == kind)
            .copied()
            .unwrap_or(K::Other);
        ::std::io::Error::new(kind, message)
    }

    fn nanos(ns: &crate::port_bindings::BigInt) -> i128 {
        ns.to_i128().expect("time out of range")
    }

    fn big(ns: u128) -> crate::port_bindings::BigInt {
        crate::port_bindings::BigInt::from_i128(i128::try_from(ns).expect("time out of range"))
    }

    pub fn duration(ns: &crate::port_bindings::BigInt) -> ::core::time::Duration {
        let ns = u128::try_from(nanos(ns)).expect("negative duration");
        ::core::time::Duration::from_nanos_u128(ns)
    }

    pub fn duration_ns(d: ::core::time::Duration) -> crate::port_bindings::BigInt {
        big(d.as_nanos())
    }

    /// BAML holds a time as nanoseconds since the Unix epoch.
    pub fn system_time(ns: &crate::port_bindings::BigInt) -> ::std::time::SystemTime {
        let ns = nanos(ns);
        let d = ::core::time::Duration::from_nanos_u128(ns.unsigned_abs());
        if ns < 0 {
            ::std::time::UNIX_EPOCH - d
        } else {
            ::std::time::UNIX_EPOCH + d
        }
    }

    pub fn system_time_ns(t: ::std::time::SystemTime) -> crate::port_bindings::BigInt {
        match t.duration_since(::std::time::UNIX_EPOCH) {
            Ok(d) => big(d.as_nanos()),
            Err(e) => crate::port_bindings::BigInt::from_i128(
                -i128::try_from(e.duration().as_nanos()).expect("time out of range"),
            ),
        }
    }

    /// An `Instant` as far in the past as the wall clock says `ns` is.
    pub fn instant(ns: &crate::port_bindings::BigInt) -> ::std::time::Instant {
        let now = ::std::time::Instant::now();
        let age = ::std::time::SystemTime::now()
            .duration_since(system_time(ns))
            .unwrap_or_default();
        now.checked_sub(age).unwrap_or(now)
    }

    pub fn instant_ns(t: ::std::time::Instant) -> crate::port_bindings::BigInt {
        system_time_ns(::std::time::SystemTime::now() - t.elapsed())
    }

    /// `s` as a BAML string, which must be UTF-8.
    pub fn os_text<T: AsRef<::std::ffi::OsStr> + ?Sized>(s: &T) -> crate::port_bindings::BamlStr {
        let s = s.as_ref();
        s.to_str()
            .map(crate::port_bindings::BamlStr::from)
            .unwrap_or_else(|| panic!("non-UTF-8 OS string {s:?} can't cross into BAML"))
    }
}
"#;

/// The owned form of an OS string type, which a BAML string converts into.
fn owned_os_text(path: &str) -> &'static str {
    if path.starts_with("::std::path") {
        "::std::path::PathBuf"
    } else {
        "::std::ffi::OsString"
    }
}

fn scalar(s: ScalarTy) -> String {
    match s {
        ScalarTy::Bool => "bool".into(),
        ScalarTy::Char => "char".into(),
        ScalarTy::Integer(i) => int(i),
        ScalarTy::Float(f) => format!("{f:?}").to_lowercase(),
    }
}

fn int(i: IntegerTy) -> String {
    match i {
        IntegerTy::Signed(t) => format!("{t:?}").to_lowercase(),
        IntegerTy::Unsigned(t) => format!("{t:?}").to_lowercase(),
    }
}

fn array_len(n: &charon_lib::ast::ConstantExpr) -> Result<u128, String> {
    match n.kind() {
        charon_lib::ast::ConstantExprKind::Integer(v) => {
            v.as_uint().ok_or_else(|| "negative array length".into())
        }
        _ => Err("array length is not a literal".into()),
    }
}

/// `s` as a Rust identifier, raw if it is a keyword.
pub(crate) fn ident(s: &str) -> String {
    const KEYWORDS: &[&str] = &[
        "as", "async", "await", "box", "break", "const", "continue", "dyn", "else", "enum",
        "extern", "false", "fn", "for", "gen", "if", "impl", "in", "let", "loop", "match", "mod",
        "move", "mut", "pub", "ref", "return", "static", "struct", "trait", "true", "try", "type",
        "unsafe", "use", "where", "while", "yield", "abstract", "become", "do", "final", "macro",
        "override", "priv", "typeof", "unsized", "virtual",
    ];
    if KEYWORDS.contains(&s) {
        format!("r#{s}")
    } else {
        s.to_owned()
    }
}

/// The type of the number that the std type `r`, which is `n`, holds.
fn std_number_ty(n: StdNumber, r: &TypeDeclRef) -> Ty {
    let bits = |i| TyKind::Scalar(ScalarTy::Integer(IntegerTy::Unsigned(i))).into_ty();
    match n {
        StdNumber::NonZero => r.generics.types[TypeVarId::new(0)].clone(),
        StdNumber::Ipv4 => bits(charon_lib::ast::UIntTy::U32),
        StdNumber::Ipv6 => bits(charon_lib::ast::UIntTy::U128),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keywords_become_raw() {
        assert_eq!(ident("type"), "r#type");
        assert_eq!(ident("value"), "value");
    }
}
