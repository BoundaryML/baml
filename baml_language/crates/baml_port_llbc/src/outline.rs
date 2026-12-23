//! Outlining: a function that calls Rust BAML can't reach still ports when
//! some of its statements hold every such call. Each run of consecutive ones
//! stays in Rust, as a function generated next to the original in the patched
//! copy of its file, and the ported body calls it through the shim in their
//! place. The generated function is the statements' own text, with each
//! `return` rewritten to report that the function returned; it returns the
//! locals they set that the rest of the body uses. In a function that returns
//! a `Result` the generated one does too, so a `?` stays as it is, and an
//! error it returns is one the function returns.

use self::flat::Flat;
use crate::cx::{Adt, Cx};
use crate::early_exits::goes_on;
use crate::lower::llbc_diverges;
use crate::patch::Sources;
use crate::visit::VisitOnce;
use baml_codegen::Ty as B;
use charon_lib::ast::llbc_ast as llbc;
use charon_lib::ast::{
    BodyVisitable, BorrowKind, FieldId, FileId, FileName, FnPtr, FunDecl, FunDeclId, FunSource,
    GenericArgs, GenericParams, GlobalDeclId, ImplElem, LocalId, Operand, PathElem, Place,
    PlaceKind, ProjectionElem, RefKind, Region, Rvalue, ScalarTy, SpanData, Ty, TyKind, TypeDeclId,
    TypeDeclRef, TypeSource, TypeVarId,
};
use proc_macro2::{TokenStream, TokenTree};
use quote::ToTokens;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::rc::Rc;
use syn::spanned::Spanned;
use syn::visit::Visit;
use syn::visit_mut::VisitMut;

mod borrows;
mod fields;
mod flat;
mod scope;

/// Statements of a ported function that run in Rust.
#[derive(Clone)]
pub(crate) struct Outline {
    /// The statements of the function it replaces: consecutive ones of one
    /// block.
    pub stmts: BTreeSet<llbc::StatementId>,
    /// The first of them, where the call goes.
    pub first: llbc::StatementId,
    /// The locals it reads, which it takes as parameters of the same names.
    pub params: Vec<Param>,
    /// The locals it sets that the rest of the function uses, which it
    /// returns.
    pub results: Vec<SetLocal>,
    pub exit: Exit,
    /// The drops of the function's own that it does: those of what only its
    /// statements use.
    pub drops: BTreeSet<llbc::StatementId>,
    /// The drops the function does when the statements leave it: those on
    /// its way out of what is still its own.
    pub leaving: Vec<llbc::Statement>,
    /// What its `Self` is, when its source names it.
    pub self_ty: Option<Ty>,
    /// The error of the function's `Result`, when the statements can return
    /// one.
    pub throws: Option<Ty>,
    /// The statements' Rust source, each `return` rewritten for `exit`
    /// unless they always return.
    pub source: String,
    /// The callees it keeps in Rust.
    pub callees: BTreeSet<FunDeclId>,
    /// The patched copy of the function's file, relative to the port's
    /// output directory.
    pub file: PathBuf,
    /// The modules written in that file that the function is in, outermost
    /// first: the generated function goes in the innermost.
    pub modules: Vec<String>,
}

#[derive(Clone)]
pub(crate) struct Param {
    pub local: usize,
    /// The path from the local to what it takes, each field with its struct.
    pub fields: Vec<(TypeDeclId, FieldId)>,
    pub name: String,
    pub ty: Ty,
    pub pass: Pass,
    /// Whether all of what it takes is there when the statements run: the
    /// function moves no part of it out.
    pub whole: bool,
    /// Whether no other parameter can reach what it takes, or a part of it.
    pub apart: bool,
}

/// How an outline gets a local of its function.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pass {
    /// As it is: a copy of a scalar or a reference, or moved in.
    Value,
    Borrow(RefKind),
    /// As it is, and the outline's results give it a new value.
    Replaced,
    /// The list a `&mut` local refers to, by value: the outline's results
    /// give it new contents.
    Refilled,
}

#[derive(Clone)]
pub(crate) struct SetLocal {
    pub local: usize,
    pub name: String,
    pub ty: Ty,
    /// Whether the local is a `&mut` to a list, and the result its contents
    /// (see [`Pass::Refilled`]).
    pub refilled: bool,
}

impl SetLocal {
    /// The type it crosses as: a `Result` has no owned form, so one comes
    /// as its error, then its value unless that is `()`, each `null` when
    /// there is the other.
    pub(crate) fn crossing_ty(&self, cx: &Cx, g: &GenericParams) -> B {
        let Some((ok, error)) = cx.result_args(&self.ty) else {
            return cx.ty(&self.ty, g);
        };
        let maybe = |t: &Ty| B::Optional(Box::new(cx.ty(t, g)));
        if cx.is_unit(ok) {
            maybe(error)
        } else {
            B::Tuple(vec![maybe(error), maybe(ok)])
        }
    }

    /// The value it has at the end of the outline.
    pub(crate) fn source(&self) -> String {
        if self.refilled {
            format!("{AT}{}", self.name)
        } else {
            self.name.clone()
        }
    }
}

/// Starts the name of the list a [`Pass::Refilled`] parameter refers to.
pub(crate) const AT: &str = "__at_";

/// What an outline's source calls the function's `self` and `Self`, which a
/// free function can't use.
pub(crate) const SELF: &str = "__self";
pub(crate) const SELF_TY: &str = "__Self";

impl Param {
    /// Its name in the outline's source.
    pub(crate) fn rust_name(&self) -> &str {
        if self.name == "self" {
            SELF
        } else {
            &self.name
        }
    }

    /// The type of the outline's parameter.
    pub(crate) fn param_ty(&self) -> Ty {
        match self.pass {
            Pass::Borrow(kind) => TyKind::Ref(Region::Erased, self.ty.clone(), kind).into_ty(),
            Pass::Value | Pass::Replaced | Pass::Refilled => self.ty.clone(),
        }
    }
}

/// How control leaves outlined statements, other than with an error.
#[derive(Clone)]
pub(crate) enum Exit {
    /// Only by finishing them.
    Finishes,
    /// Possibly by returning from the function, whose result (or the `Ok` of
    /// it) is of this type: the outline returns `Some` of it then, else
    /// `None`.
    Returns(Ty),
    /// Possibly by returning from a function with no result: the outline
    /// returns whether it did, or `None` then when it has results.
    ReturnsUnit,
    /// Always by returning from the function, whose result (or the `Ok` of
    /// it) is of this type: the outline returns it.
    Always(Ty),
}

impl Outline {
    /// The type of `results`, in BAML; `None` when there are none.
    pub(crate) fn results_ty(&self, cx: &Cx, g: &GenericParams) -> Option<B> {
        let mut types: Vec<B> = self.results.iter().map(|r| r.crossing_ty(cx, g)).collect();
        match types.len() {
            0 | 1 => types.pop(),
            _ => Some(B::Tuple(types)),
        }
    }

    /// The parameters whose targets cross by copy and come back changed:
    /// each `&mut` to what is no handle. Their new values follow what the
    /// outline returns, however it ends.
    pub(crate) fn in_out(&self, cx: &Cx) -> Vec<&Param> {
        let copied = |p: &&Param| match p.param_ty().kind() {
            TyKind::Ref(_, inner, RefKind::Mut) => {
                !matches!(inner.kind(), TyKind::Adt(r) if cx.rust_type_ref(r).is_some())
            }
            _ => false,
        };
        self.params.iter().filter(copied).collect()
    }

    /// How the value of [`Self::value_ty`] comes beside an error that
    /// comes apart from it, as it does from an outline that gives new
    /// values and can fail: `None` when there is no value, else its type,
    /// and whether it is `null` only when there is an error.
    pub(crate) fn value_apart(&self, cx: &Cx, g: &GenericParams) -> Option<(B, bool)> {
        Some(match self.value_ty(cx, g)? {
            t @ B::Optional(_) => (t, false),
            t => (B::Optional(Box::new(t)), true),
        })
    }

    /// What its binding returns, in BAML.
    pub(crate) fn binding_ty(&self, cx: &Cx, g: &GenericParams) -> B {
        let value = self.value_ty(cx, g);
        let news: Vec<B> = self
            .in_out(cx)
            .iter()
            .map(|p| cx.ty(&p.param_ty(), g))
            .collect();
        match &self.throws {
            Some(e) if news.is_empty() => {
                B::Throws(Box::new(value.unwrap_or(B::Void)), Box::new(cx.ty(e, g)))
            }
            Some(e) => {
                let error = B::Optional(Box::new(cx.ty(e, g)));
                let value = self.value_apart(cx, g).map(|(t, _)| t);
                crate::writes::in_out_result(error, value.into_iter().chain(news))
            }
            None if news.is_empty() => value.unwrap_or(B::Void),
            None => crate::writes::in_out_result(value.unwrap_or(B::Void), news.into_iter()),
        }
    }

    /// The types its signature names.
    fn types(&self) -> impl Iterator<Item = &Ty> {
        let exit = match &self.exit {
            Exit::Returns(t) | Exit::Always(t) => Some(t),
            Exit::Finishes | Exit::ReturnsUnit => None,
        };
        let params = self.params.iter().map(|p| &p.ty);
        let results = self.results.iter().map(|r| &r.ty);
        let rest = exit.into_iter().chain(&self.throws).chain(&self.self_ty);
        params.chain(results).chain(rest)
    }

    /// What it returns when it does not throw, in BAML; `None` for nothing.
    pub(crate) fn value_ty(&self, cx: &Cx, g: &GenericParams) -> Option<B> {
        let results = self.results_ty(cx, g);
        match &self.exit {
            Exit::Finishes => results,
            Exit::ReturnsUnit => Some(results.map_or(B::Bool, |t| B::Optional(Box::new(t)))),
            Exit::Returns(t) => Some(B::Optional(Box::new(cx.ty(t, g)))),
            Exit::Always(t) => (!cx.is_unit(t)).then(|| cx.ty(t, g)),
        }
    }
}

/// The name of the `i`th outline of `f`, in BAML and in Rust.
pub(crate) fn name(cx: &Cx, f: FunDeclId, i: usize) -> String {
    let f = cx.fn_name(f);
    match i {
        0 => format!("{f}__outline"),
        _ => format!("{f}__outline_{}", i + 1),
    }
}

/// What there is to outline some statements with.
struct Attempt {
    /// The outline that takes the fields it uses of what it borrows.
    by_field: Option<Outline>,
    /// The one that takes whole structs.
    whole: Result<Outline, String>,
}

impl Attempt {
    /// The first of the two that `accept` does.
    fn choose(&self, accept: Accept) -> Result<Outline, String> {
        if let Some(fields) = &self.by_field
            && accept(fields).is_ok()
        {
            return Ok(fields.clone());
        }
        let whole = self.whole.as_ref().map_err(Clone::clone)?;
        accept(whole).map(|()| whole.clone())
    }
}

/// Says why an outline can't be used, if it can't.
pub(crate) type Accept<'f> = &'f dyn Fn(&Outline) -> Result<(), String>;

/// How many statements with no call in them an outline takes on either side to
/// become one that can cross.
const MOST_ADDED: usize = 3;

/// The module of the generated functions, at the end of each patched file
/// that has one.
pub(crate) const MODULE: &str = "__baml_outlines";

/// Finds outlines.
pub(crate) struct Outliner<'c, 'a> {
    cx: &'c Cx<'a>,
    sources: &'c Sources,
    memo: &'c Memo,
    /// The generic function that each copy was made of.
    copied: BTreeMap<FunDeclId, FunDeclId>,
}

type Tried = HashMap<(Loc, Loc), Rc<Attempt>>;

/// The leaf statements of a function that mention others, with those.
type Leaves = Vec<(SpanData, BTreeSet<FunDeclId>)>;

/// [`Leaves`], with how many copies of functions there were when they were
/// read: a mention of a function is of its copy once that is made.
type LeavesThen = (usize, Rc<Leaves>);

/// What outliners found that does not depend on what is bound.
#[derive(Default)]
pub(crate) struct Memo {
    files: Files,
    /// What [`Outliner::try_stmts`] gave for the statements of each function,
    /// by where they start and end.
    tried: RefCell<HashMap<FunDeclId, Tried>>,
    leaves: RefCell<HashMap<FunDeclId, LeavesThen>>,
    flat: RefCell<HashMap<FunDeclId, Rc<Flat>>>,
    /// Whether each function asked about is one only tests have.
    only_in_tests: RefCell<HashMap<FunDeclId, bool>>,
    /// What [`may_have_tests`] says of each file asked about.
    may_have_tests: RefCell<HashMap<FileId, bool>>,
    /// The parts of locals that each function moves out, by local.
    moved: RefCell<HashMap<FunDeclId, Rc<[Moved]>>>,
    /// What [`borrows::lenders`] gives for each function asked about.
    lenders: RefCell<HashMap<FunDeclId, Rc<Lenders>>>,
}

/// A local and the part of it that is moved out.
type Moved = (usize, fields::Path);

/// The locals that each local of a function may borrow from.
type Lenders = BTreeMap<usize, BTreeSet<usize>>;

impl Memo {
    /// Forgets `f`, whose body or types changed.
    pub(crate) fn forget(&mut self, f: FunDeclId) {
        self.tried.get_mut().remove(&f);
        self.leaves.get_mut().remove(&f);
        self.flat.get_mut().remove(&f);
        self.moved.get_mut().remove(&f);
        self.lenders.get_mut().remove(&f);
    }
}

impl<'c, 'a> Outliner<'c, 'a> {
    pub(crate) fn new(cx: &'c Cx<'a>, sources: &'c Sources, memo: &'c Memo) -> Self {
        let copies = cx.copy_ids.iter();
        Outliner {
            cx,
            sources,
            memo,
            copied: copies.map(|((of, _), copy)| (*copy, *of)).collect(),
        }
    }

    /// The outlines of the innermost statements of `d` that hold every
    /// mention of `callees` and all of `holes`, or why there are none.
    pub(crate) fn outline(
        &self,
        d: &FunDecl,
        callees: &BTreeSet<FunDeclId>,
        holes: &[SpanData],
        accept: Accept,
    ) -> Result<Vec<Outline>, String> {
        let charon_lib::ast::Body::Structured(body) = &d.body else {
            return Err("no body".into());
        };
        if !matches!(
            d.src,
            FunSource::Normal | FunSource::InherentImpl { .. } | FunSource::TraitImpl { .. }
        ) {
            return Err("not a function".into());
        }
        // A copy has the source of the generic function it was made of.
        let written = match self.copied.get(&d.def_id) {
            Some(of) => &self.cx.k.fun_decls[*of],
            None => d,
        };
        // An outline is not generic, so it can name none of these.
        let types = written.generics.types.iter().map(|t| t.name.clone());
        let consts = written.generics.const_generics.iter();
        let parameters: Vec<String> = types.chain(consts.map(|c| c.name.clone())).collect();
        let name: Vec<&PathElem> = d.item_meta.name.elems().collect();
        let (PathElem::Ident(last, _), rest) = name.split_last().ok_or("no name")? else {
            return Err("no name".into());
        };
        let imp = match rest.split_last() {
            Some((PathElem::Impl(imp), _)) => Some(imp),
            _ => None,
        };
        let modules = &rest[..rest.len() - usize::from(imp.is_some())];
        if !modules.iter().all(|e| matches!(e, PathElem::Ident(..))) {
            return Err("declared in a function".into());
        }
        let self_ty = match imp {
            None => None,
            Some(ImplElem::Ty(t)) => Some(t.skip_binder.clone()),
            Some(ImplElem::Trait { impl_id: id, .. }) => {
                let imp = &self.cx.k.trait_impls[*id].impl_trait;
                imp.generics.types.iter().next().cloned()
            }
        };
        let span = d.item_meta.span.data();
        let (file, copy, parsed) = self.file_of(d)?;
        let (at, block) = parsed
            .fn_block(last.as_str(), span.beg.line, imp.is_some())
            .ok_or("not declared in a module of its file")?;
        let module = parsed.module(at);

        let mut sites = holes.to_vec();
        let leaves = self.leaves(d.def_id, &body.body);
        let hit = leaves.iter().filter(|(_, fs)| !fs.is_disjoint(callees));
        sites.extend(hit.map(|(span, _)| *span));
        if sites.is_empty() {
            return Err("no statement calls them".into());
        }

        if sites.iter().any(|s| s.file_id != span.file_id) {
            return Err("a call comes from another file".into());
        }
        let is_item = |s: &&syn::Stmt| matches!(s, syn::Stmt::Item(_));
        let mut own_uses = Uses(vec![]);
        own_uses.visit_block(block);
        let test_uses = module.iter().filter_map(|item| match item {
            syn::Item::Use(u) if crate::emit::is_test(d) => {
                let mut names = vec![];
                functions(&u.tree, &mut names);
                Some(Use {
                    names,
                    text: test_use(u)?.to_string(),
                    block: None,
                })
            }
            _ => None,
        });
        let uses = own_uses.0.into_iter().chain(test_uses).collect();
        let mut unset = Unset::default();
        unset.visit_block(block);
        let mut declared = Declared(vec![]);
        declared.visit_block(block);
        let inner = block.stmts.iter().filter_map(|s| match s {
            syn::Stmt::Item(item) => Some(item),
            _ => None,
        });
        let items = module.iter().chain(inner);
        let nameable = self.sources.nameable(&file.crate_name);
        let own = Own {
            d,
            body,
            accept,
            check: &|o| {
                if o.self_ty.is_some() && !self_ty.as_ref().is_some_and(is_closed) {
                    return Err("its `Self` has no type".into());
                }
                let mut crates = o.types().flat_map(|t| crates_of(self.cx, t));
                let foreign = |k: &String| self.sources.has_crate(k) && !nameable.contains(k);
                if let Some(k) = crates.find(foreign) {
                    return Err(format!("its crate does not depend on `{k}`"));
                }
                if let Some(p) = parameters.iter().find(|p| mentions_word(&o.source, p)) {
                    return Err(format!("it names the type parameter `{p}`"));
                }
                let within = |id: &TypeDeclId| {
                    let decl = self.cx.k.type_decls.get(*id);
                    decl.map(|t| t.item_meta.span.data()).is_some_and(|at| {
                        at.file_id == span.file_id && span.beg <= at.beg && at.end <= span.end
                    })
                };
                let mut local = false;
                o.types()
                    .for_each(|t| t.visit_once(|id: &TypeDeclId| local |= within(id)));
                if local {
                    return Err("it takes a type declared in the function".into());
                }
                let lost = |(name, text): &&(String, Option<String>)| {
                    let carried = text.as_ref().is_some_and(|t| o.source.contains(t));
                    !carried && mentions_word(&o.source, name)
                };
                if let Some((name, _)) = declared.0.iter().find(lost) {
                    return Err(format!("it names `{name}`, declared in the function"));
                }
                if written.def_id != d.def_id
                    && let charon_lib::ast::Body::Structured(of) = &written.body
                    && let Some(m) = scope::lost_method(self.cx, (of, body), &o.stmts, &items)
                {
                    return Err(format!("it calls `{m}` of a type parameter"));
                }
                Ok(())
            },
            self_ty: self_ty.clone(),
            uses,
            unset: unset.0,
        };
        let mut covered = 0;
        let mut found = self.cover(&own, &block.stmts, true, &sites, &mut covered)?;
        if covered == block.stmts.iter().filter(|s| !is_item(s)).count() {
            return Err("it is all of the function".into());
        }
        for o in &mut found {
            o.callees.clone_from(callees);
            o.file.clone_from(&copy);
            o.modules = parsed.module_names(at);
        }
        Ok(found)
    }

    /// The file `d` is written in, the patched copy of it, and what it parses
    /// to.
    fn file_of(
        &self,
        d: &FunDecl,
    ) -> Result<(&'a charon_lib::ast::File, PathBuf, Rc<Parsed>), String> {
        let at = d.item_meta.span.data().file_id;
        let file = self.cx.k.files.get(at).ok_or("its file is unknown")?;
        let FileName::Local(path) = &file.name else {
            return Err("its file is not local".into());
        };
        let copy = self
            .sources
            .copy_of(&file.crate_name, path)
            .ok_or("its file has no patched copy")?;
        let parsed = self.memo.files.parsed(self.cx, at);
        Ok((file, copy, parsed.ok_or("its file does not parse")?))
    }

    /// Where the function `d`, which is no method, is written: the patched
    /// copy of its file, and the modules written there that it is in,
    /// outermost first.
    pub(crate) fn written_in(&self, d: &FunDecl) -> Result<(PathBuf, Vec<String>), String> {
        let (_, copy, parsed) = self.file_of(d)?;
        let Some(PathElem::Ident(name, _)) = d.item_meta.name.elems().last() else {
            return Err("no name".into());
        };
        let line = d.item_meta.span.data().beg.line;
        let (at, _) = parsed
            .fn_block(name.as_str(), line, false)
            .ok_or("not declared in a module of its file")?;
        Ok((copy, parsed.module_names(at)))
    }

    /// Outlines of statements in `stmts`, or in blocks nested in them, that
    /// hold all of `sites`: as few statements in each as will do. Adds how
    /// many of `stmts` they take whole to `covered`. `tail` says whether the
    /// value of `stmts` is the function's.
    fn cover(
        &self,
        own: &Own,
        stmts: &[syn::Stmt],
        tail: bool,
        sites: &[SpanData],
        covered: &mut usize,
    ) -> Result<Vec<Outline>, String> {
        let spans: Vec<(Loc, Loc)> = stmts.iter().map(|s| syn_span(s.span())).collect();
        let mut by_stmt: BTreeMap<usize, Vec<SpanData>> = BTreeMap::new();
        // What the function does at its end, such as the drop of what is left
        // of a value, is done with its last statement.
        let ends = |site: &SpanData| {
            let at = (site.beg.line as usize, site.beg.col as usize);
            (tail && spans.last().is_some_and(|last| last.1 <= at)).then(|| spans.len() - 1)
        };
        for site in sites {
            let at = spans.iter().position(|s| contains(*s, site));
            let at = at.or_else(|| ends(site));
            let at = at.ok_or("no statements hold every call")?;
            by_stmt.entry(at).or_default().push(*site);
        }
        let last = by_stmt.keys().next_back().copied().unwrap_or(0);
        let mut out = vec![];
        let mut next = 0;
        for (&at, sites) in &by_stmt {
            if at < next {
                continue;
            }
            let is_tail = |i: usize| {
                tail && i + 1 == stmts.len() && matches!(stmts[i], syn::Stmt::Expr(_, None))
            };
            let nested = self.cover_nested(own, &stmts[at], is_tail(at), sites);
            if let Ok(found) = nested {
                out.extend(found);
                next = at + 1;
                continue;
            }
            let mut why = nested.err().flatten();
            // More statements after it, up to the last that has a call, then
            // more before it, such as the `let` of a local it changes, then
            // more on both sides, such as the uses of a borrow it makes.
            let after = (at..=last).map(|end| (at, end));
            let before = (next..at).rev().map(|start| (start, at));
            let ends = at + 1..stmts.len().min(at + MOST_ADDED + 1);
            let around = ends.flat_map(|end| {
                let starts = (next.max(at.saturating_sub(MOST_ADDED))..=at).rev();
                starts.map(move |start| (start, end))
            });
            let mut around: Vec<_> = around
                .filter(|(start, end)| *start < at || *end > last)
                .collect();
            around.sort_by_key(|(start, end)| end - start);
            // Then all that follows: what ends the function can take what
            // it moves only a part of.
            let rest = (next..=at).rev().map(|start| (start, stmts.len() - 1));
            let mut tries = after.chain(before).chain(around).chain(rest);
            let found = tries.find_map(|(start, end)| {
                let key = (spans[start].0, spans[end].1);
                let tried = self
                    .tried(own, &stmts[start..=end], key, is_tail(end))
                    .choose(own.accept);
                match tried {
                    Ok(o) => Some((o, start, end)),
                    Err(e) => {
                        why.get_or_insert(e);
                        None
                    }
                }
            });
            let Some((o, start, end)) = found else {
                return Err(why.unwrap_or_else(|| "no statements hold every call".into()));
            };
            out.push(o);
            *covered += end + 1 - start;
            next = end + 1;
        }
        Ok(out)
    }

    /// [`Self::cover`] for the blocks directly in `s`; the error is why one
    /// fails, if they hold every site at all.
    fn cover_nested(
        &self,
        own: &Own,
        s: &syn::Stmt,
        tail: bool,
        sites: &[SpanData],
    ) -> Result<Vec<Outline>, Option<String>> {
        let mut blocks = Blocks::default();
        blocks.visit_stmt(s);
        let tail = tail
            && matches!(
                s,
                syn::Stmt::Expr(
                    syn::Expr::If(_) | syn::Expr::Match(_) | syn::Expr::Block(_),
                    _
                )
            );
        let mut by_block: BTreeMap<usize, Vec<SpanData>> = BTreeMap::new();
        let spans = blocks.0.iter().map(|(b, around)| {
            let stmts = b.iter().map(|s| syn_span(s.span()));
            (stmts.collect::<Vec<(Loc, Loc)>>(), *around)
        });
        let spans: Vec<BlockSpans> = spans.collect();
        for site in sites {
            // What a block that ends the function does at its end, the
            // function does at its own.
            let holds = |(stmts, around): &BlockSpans| {
                let at = (site.beg.line as usize, site.beg.col as usize);
                stmts.iter().any(|s| contains(*s, site))
                    || tail
                        && contains(*around, site)
                        && stmts.last().is_some_and(|last| last.1 <= at)
            };
            let at = spans.iter().position(holds).ok_or(None)?;
            by_block.entry(at).or_default().push(*site);
        }
        let mut out = vec![];
        for (at, sites) in by_block {
            out.extend(self.cover(own, &blocks.0[at].0, tail, &sites, &mut 0)?);
        }
        Ok(out)
    }

    /// The list a `&mut` to it stands for, when it crosses by copy.
    fn refilled(&self, t: &Ty) -> Option<Ty> {
        match t.kind() {
            TyKind::Ref(_, list, RefKind::Mut)
                if matches!(list.kind(), TyKind::Adt(_))
                    && crate::boundary::in_out_elem(self.cx, list).is_some() =>
            {
                Some(list.clone())
            }
            _ => None,
        }
    }

    /// Whether a changed value of `t` crosses as a new one.
    fn is_replaceable(&self, t: &Ty) -> bool {
        match t.kind() {
            TyKind::Scalar(_) => true,
            TyKind::Adt(r) if self.cx.adt(r) == Adt::String => true,
            _ => crate::boundary::in_out_elem(self.cx, t).is_some(),
        }
    }

    fn only_in_tests(&self, id: FunDeclId) -> bool {
        if let Some(known) = self.memo.only_in_tests.borrow().get(&id) {
            return *known;
        }
        let path = crate::shim::source_path(self.cx, id);
        let tested = self
            .sources
            .is_tested(path.split("::").next().unwrap_or_default());
        let only = if tested {
            crate::shim::test_only(self.cx, self.sources, id)
        } else {
            self.cx.k.fun_decls.get(id).is_some_and(|d| {
                let at = d.item_meta.span.data();
                // Most files have nothing for tests alone, and need no
                // parsing to say so.
                let may_have_tests = || {
                    let text = self.cx.k.files.get(at.file_id);
                    text.and_then(|f| f.contents.as_deref())
                        .is_some_and(may_have_tests)
                };
                let mut known = self.memo.may_have_tests.borrow_mut();
                *known.entry(at.file_id).or_insert_with(may_have_tests)
                    && (self.memo.files.parsed(self.cx, at.file_id))
                        .is_some_and(|f| f.only_in_tests(at.beg.line))
            })
        };
        self.memo.only_in_tests.borrow_mut().insert(id, only);
        only
    }

    /// [`Self::try_stmts`], which gives the same for the same statements:
    /// `key` is where they start and end.
    fn tried(&self, own: &Own, stmts: &[syn::Stmt], key: (Loc, Loc), tail: bool) -> Rc<Attempt> {
        let failed = |why: String| Attempt {
            by_field: None,
            whole: Err(why),
        };
        let of = own.d.def_id;
        let known = &self.memo.tried;
        if let Some(known) = known.borrow().get(&of).and_then(|t| t.get(&key)) {
            return Rc::clone(known);
        }
        let found = self.try_stmts(own, stmts, tail).unwrap_or_else(failed);
        let found = Rc::new(found);
        let mut tried = known.borrow_mut();
        tried.entry(of).or_default().insert(key, Rc::clone(&found));
        found
    }

    /// The statements of the body of `own`, read once.
    fn flat(&self, own: &Own) -> Rc<Flat> {
        let mut known = self.memo.flat.borrow_mut();
        let flat = known.entry(own.d.def_id);
        Rc::clone(flat.or_insert_with(|| Rc::new(Flat::of(&own.body.body))))
    }

    /// The parts of locals that the body of `own` moves out. A reference
    /// gives none of what it refers to away.
    fn moved(&self, own: &Own) -> Rc<[Moved]> {
        let mut known = self.memo.moved.borrow_mut();
        let moved = known.entry(own.d.def_id).or_insert_with(|| {
            let locals = &own.body.locals.locals;
            let mut out = vec![];
            own.body.body.dyn_visit_in_body(|o: &Operand| {
                if let Operand::Move(p) = o
                    && matches!(p.kind, PlaceKind::Projection(_))
                    && let Some((l, path)) = fields::path_in(self.cx, p)
                    && !matches!(locals[LocalId::new(l)].ty.kind(), TyKind::Ref(..))
                {
                    out.push((l, path));
                }
            });
            Rc::from(out)
        });
        Rc::clone(moved)
    }

    fn lenders(&self, own: &Own) -> Rc<Lenders> {
        let mut known = self.memo.lenders.borrow_mut();
        let lenders = known
            .entry(own.d.def_id)
            .or_insert_with(|| Rc::new(borrows::lenders(self.cx, &own.body.body)));
        Rc::clone(lenders)
    }

    /// Says of each of `params`, those of one outline of `own`, whether it
    /// is whole and apart from the others. Two that are of one local are
    /// apart when neither is a part of the other. Of two locals, one that
    /// holds no reference and is behind none is apart from all; one that
    /// may borrow is apart from what it does not borrow from; and nothing
    /// tells two apart that both may borrow, but that one of them is only
    /// text and numbers, of which a copy crosses.
    fn mark(&self, own: &Own, params: &mut [Param]) {
        let locals = &own.body.locals.locals;
        let behind = |p: &Param| borrows::may_borrow(&locals[LocalId::new(p.local)].ty);
        let copied = |p: &Param| {
            let mut copied = true;
            p.ty.visit_once(|r: &TypeDeclRef| {
                copied &= matches!(
                    self.cx.adt(r),
                    Adt::Unit | Adt::Str | Adt::String | Adt::Tuple | Adt::Vec | Adt::Option
                );
            });
            copied
        };
        let moved = self.moved(own);
        let mut lenders = None;
        let mut borrows_from = |a: &Param, b: &Param| {
            let lenders = lenders.get_or_insert_with(|| self.lenders(own));
            lenders
                .get(&a.local)
                .is_some_and(|from| from.contains(&b.local))
        };
        let mut reaches = |q: &Param, p: &Param| {
            if q.local == p.local {
                return fields::overlap(&q.fields, &p.fields);
            }
            match (behind(q), behind(p)) {
                (false, false) => false,
                _ if copied(q) || copied(p) => false,
                (true, true) => true,
                (true, false) => borrows_from(q, p),
                (false, true) => borrows_from(p, q),
            }
        };
        let apart: Vec<bool> = (0..params.len())
            .map(|i| {
                let others = params.iter().enumerate().filter(|(j, _)| *j != i);
                !others.into_iter().any(|(_, q)| reaches(q, &params[i]))
            })
            .collect();
        for (p, apart) in params.iter_mut().zip(apart) {
            p.apart = apart;
            let gone = |(l, path): &(usize, fields::Path)| {
                *l == p.local && fields::overlap(path, &p.fields)
            };
            p.whole = !moved.iter().any(gone);
        }
    }

    /// What [`mentioned`] gives for each leaf statement of `body`, the body of
    /// `f`.
    fn leaves(&self, f: FunDeclId, body: &llbc::Block) -> Rc<Leaves> {
        let copies = self.cx.copy_ids.len();
        if let Some((then, known)) = self.memo.leaves.borrow().get(&f)
            && *then == copies
        {
            return Rc::clone(known);
        }
        let leaves = RefCell::new(vec![]);
        let keep = |s: &llbc::Statement| {
            let fs = mentioned(self.cx, s);
            if !fs.is_empty() {
                leaves.borrow_mut().push((s.span.data(), fs));
            }
            false
        };
        leaf_spans(body, &keep, &|_| false, &mut vec![]);
        let leaves = Rc::new(leaves.into_inner());
        let mut known = self.memo.leaves.borrow_mut();
        known.insert(f, (copies, Rc::clone(&leaves)));
        leaves
    }

    /// The outlines of `stmts`, their `callees` and `file` left to the caller.
    fn try_stmts(&self, own: &Own, stmts: &[syn::Stmt], tail: bool) -> Result<Attempt, String> {
        let (Some(head), Some(last)) = (stmts.first(), stmts.last()) else {
            return Err("no statements".into());
        };
        let (d, body) = (own.d, own.body);
        let span = (
            d.item_meta.span.data().file_id,
            start(head.span()),
            syn_span(last.span()).1,
        );
        let mut scan = Scan::default();
        for s in stmts {
            scan.visit_stmt(s);
        }
        if let Some(why) = scan.leaves {
            return Err(why.into());
        }
        let output = &d.signature.output;
        let result = match output.kind() {
            TyKind::Adt(r) if self.cx.adt(r) == Adt::Result => {
                let arg = |i: usize| r.generics.types[TypeVarId::new(i)].clone();
                Some((arg(0), arg(1)))
            }
            _ => None,
        };
        if scan.tries && result.is_none() {
            return Err("it has a `?` on an `Option`".into());
        }
        // A last expression with no `;` whose value is the function's.
        let is_tail = tail
            && !matches!(last, syn::Stmt::Expr(syn::Expr::Return(_), _))
            && !self.cx.is_unit(output)
            && sets_result(&body.body, span);
        let returns = scan.returns || scan.tries || is_tail;
        let flat = self.flat(own);
        let Within {
            held,
            first,
            after,
            epi,
        } = region(&body.body, span, &flat.leaving)?;
        if !epi.ids.is_empty() && !returns {
            return Err("it leaves the function without a `return`".into());
        }
        let ids: BTreeSet<llbc::StatementId> = held.iter().map(|s| s.id).collect();
        let last_held = held.last().map(|s| s.id);

        let returning = is_tail || matches!(last, syn::Stmt::Expr(syn::Expr::Return(_), _));
        // The epilogues run in the ported function, as its own return, and
        // storage markers say nothing about which locals cross.
        let unmarked = |s: &mut llbc::Statement, also: &dyn Fn(llbc::StatementId) -> bool| {
            s.dyn_visit_in_body_mut(|s: &mut llbc::Statement| {
                if also(s.id)
                    || matches!(
                        s.kind,
                        llbc::StatementKind::StorageLive(_) | llbc::StatementKind::StorageDead(_)
                    )
                {
                    s.kind = llbc::StatementKind::Nop;
                }
            });
        };
        let is_last = after.iter().all(ends);
        // The flags the statements set, which say what the function still
        // owns after them.
        let mut flagged: BTreeSet<LocalId> = BTreeSet::new();
        for s in &held {
            each_stmt(s, &mut |s| {
                if let llbc::StatementKind::Assign(flag, _) = &s.kind
                    && sets_drop_flag(&s.kind)
                {
                    flagged.extend(flag.local_id());
                }
            });
        }
        let mut taken: Vec<llbc::Statement> = held.into_iter().cloned().collect();
        for s in &mut taken {
            unmarked(s, &|id| epi.ids.contains(&id));
            // Nothing after them reads the flags of what they move.
            if returning && sets_drop_flag(&s.kind) && !is_named(body, &s.kind) {
                s.kind = llbc::StatementKind::Nop;
            }
        }
        let taken: Vec<&llbc::Statement> = taken.iter().collect();
        let mut missing = false;
        for s in &taken {
            s.visit_once(|f: &FnPtr| {
                missing |=
                    crate::inst::callee(self.cx, f).is_some_and(|(id, _)| self.only_in_tests(id));
            });
        }
        if missing {
            return Err("it calls a function that only tests have".into());
        }
        let mut mentioned = BTreeSet::new();
        for s in &taken {
            s.dyn_visit_in_body(|l: &LocalId| {
                mentioned.insert(l.index());
            });
        }
        let flat::Outside {
            locals: mut outside,
            drops,
        } = flat.outside(&ids);
        outside.extend(1..=body.locals.arg_count);
        let drops = drops.iter().filter(|(_, l, ty)| {
            mentioned.contains(l) && !outside.contains(l) && self.cx.drops(ty)
        });
        let drops: BTreeSet<llbc::StatementId> = drops.map(|(id, ..)| *id).collect();
        if !drops.is_empty() && !is_last && !returning {
            return Err("it would drop a value before its scope ends".into());
        }
        let changes = Changes::of(&taken);
        if changes.set.contains(&0) && !returns && !self.cx.is_unit(output) {
            return Err("it sets the result".into());
        }
        let mut params: Vec<Param> = vec![];
        let mut results: Vec<SetLocal> = vec![];
        for &l in mentioned.intersection(&outside) {
            let local = &body.locals.locals[LocalId::new(l)];
            if l == 0 || (changes.set.contains(&l) && self.cx.is_unit(&local.ty)) {
                continue;
            }
            let name = local
                .name
                .clone()
                .filter(|n| n == "self" || syn::parse_str::<syn::Ident>(n).is_ok())
                .ok_or("it reads a temporary of the function")?;
            let own_local = inside(&local.span.data(), span);
            let set = changes.set.contains(&l) && !returning;
            // A result can shadow what it is made of, as in `let x = f(x)`.
            let mut of_name = params.iter().filter(|p| p.name == name);
            let shadows = set && own_local && of_name.clone().all(|p| p.pass == Pass::Value);
            if of_name.next().is_some() && !shadows || results.iter().any(|r| r.name == name) {
                return Err(format!("two locals are named `{name}`"));
            }
            if set && own_local {
                results.push(SetLocal {
                    local: l,
                    name,
                    ty: local.ty.clone(),
                    refilled: false,
                });
                continue;
            }
            let reference = matches!(local.ty.kind(), TyKind::Ref(..));
            let moved = changes.moved.contains(&l) && !reference;
            // Statements can take what they move whole: nothing reads it
            // after them, unless a move was on a way that returned. Nothing at
            // all runs after statements that always return.
            let whole = !(scan.returns
                || scan.tries
                || changes.moved_in_part.contains(&l)
                || changes.set.contains(&l));
            let borrowed = changes.borrowed.contains(&l);
            let given = moved && !borrowed && (returning || whole);
            let borrowed = borrowed && !moved;
            let mut ty = local.ty.clone();
            let pass = if let Some(list) = self.refilled(&ty) {
                ty = list;
                Pass::Refilled
            } else if (set || borrowed) && self.is_replaceable(&ty) {
                Pass::Replaced
            } else if changes.set_whole.contains(&l) || (moved && !given) {
                return Err(format!("it sets or moves `{name}`"));
            } else if (borrowed || changes.set.contains(&l)) && !reference {
                // A part it assigns is written through the borrow.
                Pass::Borrow(RefKind::Mut)
            } else if reference || given || self.cx.is_copy(&ty) {
                Pass::Value
            } else {
                Pass::Borrow(RefKind::Shared)
            };
            if matches!(pass, Pass::Replaced | Pass::Refilled) {
                results.push(SetLocal {
                    local: l,
                    name: name.clone(),
                    ty: ty.clone(),
                    refilled: pass == Pass::Refilled,
                });
            }
            params.push(Param {
                local: l,
                fields: vec![],
                name,
                ty,
                pass,
                whole: true,
                apart: true,
            });
        }
        self.mark(own, &mut params);
        // The ways out of the function that start in the statements: at
        // each `return`, and at their end when the function ends there.
        let returned = epi.starts.iter().map(|start| flat.way_from(*start));
        // What ends the body has its ends in it, each a `return`.
        let ends_body = body.body.statements.last().map(|s| s.id) == last_held;
        // What follows a call that does not return is where it unwinds to.
        let goes_on = !taken.last().is_some_and(|s| never_returns(s));
        let ended =
            (is_tail && !ends_body && goes_on).then(|| last_held.and_then(|l| flat.way_after(l)));
        let mut leaving: Option<Vec<&llbc::Statement>> = None;
        // The ways share most of their drops.
        let mut dropping: HashMap<Ty, bool> = HashMap::new();
        for way in returned.chain(ended) {
            let way = way.ok_or("what follows a `return` of it is more than drops")?;
            // The statements drop what they declare and what they are given.
            let theirs = |l: LocalId| {
                let local = &body.locals.locals[l];
                let given = |p: &Param| {
                    p.local == l.index()
                        && p.pass == Pass::Value
                        && !matches!(p.ty.kind(), TyKind::Ref(..))
                };
                !outside.contains(&l.index())
                    || inside(&local.span.data(), span)
                    || params.iter().any(given)
            };
            // The statements drop what is theirs when they end: before the
            // function drops what it still owns, as Rust must.
            let mut kept: Vec<&llbc::Statement> = vec![];
            for s in way {
                let mut places = vec![];
                dropped_by(s, &mut places);
                let (mut of_theirs, mut of_others) = (false, false);
                for place in places {
                    let Some(l) = place.local_id() else {
                        continue;
                    };
                    let drops = dropping
                        .entry(place.ty.clone())
                        .or_insert_with(|| self.cx.drops(&place.ty));
                    if *drops {
                        of_theirs |= theirs(l);
                        of_others |= !theirs(l);
                    }
                }
                match (of_theirs, of_others) {
                    (false, false) => {}
                    (false, true) if reads_flag_of(s, &flagged) => {
                        return Err("it changes what the function still owns".into());
                    }
                    (false, true) => kept.push(s),
                    (true, false) if kept.is_empty() => {}
                    (true, false) => {
                        return Err("it would drop a value before one made after it".into());
                    }
                    (true, true) => {
                        return Err("what follows a `return` of it is more than drops".into());
                    }
                }
            }
            let way = kept;
            match &leaving {
                Some(known)
                    if known.len() != way.len()
                        || !known.iter().zip(&way).all(|(a, b)| drops_the_same(a, b)) =>
                {
                    return Err("its `return`s drop different values".into());
                }
                Some(_) => {}
                None => leaving = Some(way),
            }
        }
        let leaving: Vec<llbc::Statement> = leaving.into_iter().flatten().cloned().collect();
        // A result whose name a later local of the statements has would
        // return that one.
        for r in &results {
            let span_of = |l: usize| body.locals.locals[LocalId::new(l)].span.data();
            let shadowed = mentioned.iter().any(|&l| {
                let local = &body.locals.locals[LocalId::new(l)];
                l != r.local && local.name.as_deref() == Some(&r.name) && inside(&span_of(l), span)
            });
            if shadowed {
                return Err(format!("two locals are named `{}`", r.name));
            }
        }
        // The locals the statements declare end with the outline.
        let ending: BTreeSet<usize> = mentioned.difference(&outside).copied().collect();
        let kept = results.iter().map(|r| r.local);
        let kept = kept.chain(params.iter().map(|p| p.local));
        if let Some((kept, from)) = borrows::of_ending(self.cx, &taken, kept, &ending) {
            let name = |l: usize| {
                let name = body.locals.locals[LocalId::new(l)].name.clone();
                name.map_or_else(|| "a temporary".to_owned(), |n| format!("`{n}`"))
            };
            return Err(format!(
                "{} would borrow from {}, which ends with the statements",
                name(kept),
                name(from)
            ));
        }
        let value = result.as_ref().map_or(output, |(ok, _)| ok);
        let exit = if is_tail {
            Exit::Always(value.clone())
        } else if !scan.returns {
            Exit::Finishes
        } else if self.cx.is_unit(value) {
            Exit::ReturnsUnit
        } else if returning {
            Exit::Always(value.clone())
        } else {
            Exit::Returns(value.clone())
        };
        if matches!(exit, Exit::Returns(_)) && !results.is_empty() {
            return Err("it sets locals, and may return a value from the function".into());
        }
        if returns && results.iter().any(|r| r.refilled) {
            return Err("it changes a list, and may return from the function".into());
        }
        if matches!(exit, Exit::Always(_)) {
            // Nothing is left to read them.
            results.clear();
        }
        let throws = result.map(|(_, e)| e).filter(|_| returns);
        let mut rewrite = Rewrite {
            unit: matches!(exit, Exit::ReturnsUnit),
            sets: !results.is_empty(),
            result: throws.is_some(),
        };
        let mut names_self = false;
        // A `let` with no value, before the statements that give its local
        // one: nothing outside them reads it, and it is theirs to declare.
        let declared = mentioned.difference(&outside).filter_map(|&l| {
            let local = &body.locals.locals[LocalId::new(l)];
            let at = local.span.data();
            let unset = own.unset.iter().find(|(name, u)| {
                local.name.as_ref() == Some(name)
                    && at.file_id == span.0
                    && contains(syn_span(u.span()), &at)
                    && !inside(&at, span)
            });
            unset.map(|(_, u)| u.to_token_stream())
        });
        let tokens: TokenStream = declared
            .chain(stmts.iter().enumerate().map(|(i, s)| {
                let mut s = s.clone();
                if let syn::Stmt::Expr(e, None) = &s
                    && is_tail
                    && i + 1 == stmts.len()
                {
                    s = syn::parse_quote!(return #e;);
                }
                Reads(params.iter().collect()).visit_stmt_mut(&mut s);
                if !matches!(exit, Exit::Always(_)) {
                    rewrite.visit_stmt_mut(&mut s);
                    // What the outline returns follows its last statement.
                    if let syn::Stmt::Expr(_, semi @ None) = &mut s {
                        *semi = Some(syn::token::Semi::default());
                    }
                }
                without_self(s.to_token_stream(), &mut names_self)
            }))
            .collect();
        let with_uses = |tokens: &TokenStream| {
            let source = tokens.to_string();
            let in_scope = |u: &&Use| {
                u.block
                    .is_none_or(|(from, to)| from <= span.1 && span.2 <= to)
            };
            let uses: Vec<&Use> = own.uses.iter().filter(in_scope).collect();
            // A function that is carried can name another.
            let mut texts = vec![source.as_str()];
            let mut carried = vec![false; uses.len()];
            while let Some(i) = uses.iter().zip(&carried).position(|(u, c)| {
                let named = |n: &String| texts.iter().any(|t| mentions_word(t, n));
                !c && (u.names.is_empty() || u.names.iter().any(named))
            }) {
                carried[i] = true;
                texts.push(&uses[i].text);
            }
            let uses = uses.iter().zip(&carried).filter(|(_, c)| **c);
            uses.map(|(u, _)| u.text.as_str()).collect::<String>() + &source
        };
        let source = with_uses(&tokens);
        // With a shadowed parameter, its name is not all its own.
        let shadowed = results.iter().any(|r| {
            params
                .iter()
                .any(|p| p.local != r.local && p.name == r.name)
        });
        let by_field = (!shadowed)
            .then(|| fields::split(self.cx, &params, &tokens, &taken))
            .flatten()
            .map(|(mut params, tokens)| {
                self.mark(own, &mut params);
                (params, tokens)
            });
        let whole = Outline {
            stmts: ids,
            first,
            params,
            results,
            self_ty: names_self.then(|| own.self_ty.clone()).flatten(),
            exit,
            drops,
            leaving,
            throws,
            source,
            callees: BTreeSet::new(),
            file: PathBuf::new(),
            modules: vec![],
        };
        let by_field = by_field.map(|(params, tokens)| Outline {
            params,
            source: with_uses(&tokens),
            ..whole.clone()
        });
        Ok(Attempt {
            by_field: by_field.filter(|o| (own.check)(o).is_ok()),
            whole: (own.check)(&whole).map(|()| whole),
        })
    }
}

/// Whether `t` has no type parameter in it.
pub(crate) fn is_closed(t: &Ty) -> bool {
    let mut closed = true;
    t.visit_once(|t: &Ty| closed &= !matches!(t.kind(), TyKind::TypeVar(_)));
    closed
}

/// The crates of the types in `t`.
fn crates_of(cx: &Cx, t: &Ty) -> BTreeSet<String> {
    let mut crates = BTreeSet::new();
    t.visit_once(|id: &TypeDeclId| {
        if let Some(PathElem::Ident(krate, _)) = cx.k.item_name(*id).first() {
            crates.insert(krate.to_string());
        }
    });
    crates
}

/// Whether the word `name` is in `source`.
fn mentions_word(source: &str, name: &str) -> bool {
    let mut words = source.split(|c: char| !c.is_alphanumeric() && c != '_');
    words.any(|w| w == name)
}

/// The function an [`Outliner`] works on.
struct Own<'f> {
    d: &'f FunDecl,
    body: &'f llbc::ExprBody,
    /// What outlines of it need, whatever types are bound.
    check: Accept<'f>,
    accept: Accept<'f>,
    self_ty: Option<Ty>,
    /// The `use`s its statements can need, and the functions and constants
    /// declared in it, which go in front of them.
    uses: Vec<Use>,
    /// Its `let`s of one name with no value, by name.
    unset: Vec<(String, syn::Local)>,
}

/// The `let`s of one name with no value in a block, outside closures, `async`
/// blocks and nested items.
#[derive(Default)]
struct Unset(Vec<(String, syn::Local)>);

impl Visit<'_> for Unset {
    fn visit_local(&mut self, l: &syn::Local) {
        let pat = match &l.pat {
            syn::Pat::Type(t) => &*t.pat,
            pat => pat,
        };
        if let (None, syn::Pat::Ident(name)) = (&l.init, pat) {
            self.0.push((name.ident.to_string(), l.clone()));
        }
        syn::visit::visit_local(self, l);
    }
    fn visit_expr_closure(&mut self, _: &syn::ExprClosure) {}
    fn visit_expr_async(&mut self, _: &syn::ExprAsync) {}
    fn visit_item(&mut self, _: &syn::Item) {}
}

/// The items a block declares, and the blocks in it, but for what it
/// imports, by name: a function of the module can name none of them. Each
/// function and constant has its source, which an outline that names it
/// carries.
struct Declared(Vec<(String, Option<String>)>);

impl Visit<'_> for Declared {
    fn visit_item(&mut self, item: &syn::Item) {
        let (name, carried) = match item {
            syn::Item::Const(i) => (&i.ident, true),
            syn::Item::Fn(i) => (&i.sig.ident, true),
            syn::Item::Enum(i) => (&i.ident, false),
            syn::Item::Mod(i) => (&i.ident, false),
            syn::Item::Static(i) => (&i.ident, false),
            syn::Item::Struct(i) => (&i.ident, false),
            syn::Item::Trait(i) => (&i.ident, false),
            syn::Item::Type(i) => (&i.ident, false),
            syn::Item::Union(i) => (&i.ident, false),
            syn::Item::Macro(syn::ItemMacro { ident: Some(i), .. }) => (i, false),
            _ => return,
        };
        let source = carried.then(|| item.to_token_stream().to_string());
        self.0.push((name.to_string(), source));
    }
}

struct Use {
    /// The names of one of only functions, which is left out when none is
    /// used: the function can be one that only tests have. The name of a
    /// function or a constant declared in the block, in place of a `use`.
    names: Vec<String>,
    text: String,
    /// The block of the function that it is for.
    block: Option<(Loc, Loc)>,
}

/// The `use`s in a block and those nested in it, and the functions and
/// constants declared there.
struct Uses(Vec<Use>);

impl Visit<'_> for Uses {
    fn visit_block(&mut self, b: &syn::Block) {
        for s in &b.stmts {
            let names = match s {
                syn::Stmt::Item(syn::Item::Use(_)) => vec![],
                syn::Stmt::Item(syn::Item::Fn(f)) => vec![f.sig.ident.to_string()],
                syn::Stmt::Item(syn::Item::Const(c)) => vec![c.ident.to_string()],
                _ => continue,
            };
            self.0.push(Use {
                names,
                text: s.to_token_stream().to_string(),
                block: Some(syn_span(b.span())),
            });
        }
        syn::visit::visit_block(self, b);
    }

    fn visit_item(&mut self, _: &syn::Item) {}
}

/// The import `u` makes when the crate is compiled for its tests, without the
/// condition: outlines are compiled without them. A path relative to the
/// module of `u` means something else among the outlines.
fn test_use(u: &syn::ItemUse) -> Option<TokenStream> {
    let [cfg] = u.attrs.as_slice() else {
        return None;
    };
    let only_tests = cfg.path().is_ident("cfg")
        && cfg
            .parse_args::<syn::Ident>()
            .is_ok_and(|condition| condition == "test");
    let relative =
        matches!(&u.tree, syn::UseTree::Path(p) if p.ident == "super" || p.ident == "self");
    (only_tests && !relative).then(|| {
        let mut u = u.clone();
        u.attrs.clear();
        u.to_token_stream()
    })
}

/// Adds the names `tree` imports to `names` if all are of functions, as far as
/// the case of their first letters tells.
fn functions(tree: &syn::UseTree, names: &mut Vec<String>) {
    fn all(tree: &syn::UseTree, names: &mut Vec<String>) -> bool {
        let name = match tree {
            syn::UseTree::Path(p) => return all(&p.tree, names),
            syn::UseTree::Group(g) => return g.items.iter().all(|t| all(t, names)),
            syn::UseTree::Glob(_) => return false,
            syn::UseTree::Name(n) => n.ident.to_string(),
            syn::UseTree::Rename(r) => r.rename.to_string(),
        };
        let function = name.starts_with(|c: char| c.is_lowercase()) && name != "self";
        names.push(name);
        function
    }
    if !all(tree, names) {
        names.clear();
    }
}

/// The source files read so far.
#[derive(Default)]
struct Files(RefCell<BTreeMap<FileId, Option<Rc<Parsed>>>>);

impl Files {
    fn parsed(&self, cx: &Cx, id: FileId) -> Option<Rc<Parsed>> {
        let mut files = self.0.borrow_mut();
        let file = files.entry(id).or_insert_with(|| {
            let text = cx.k.files.get(id)?.contents.as_deref()?;
            syn::parse_file(text).ok().map(|f| Rc::new(Parsed::new(f)))
        });
        file.clone()
    }
}

/// A source file, with what is asked of it by line found beforehand.
struct Parsed {
    ast: syn::File,
    /// The functions of the file's modules and the methods of the impls
    /// there, by name.
    fns: HashMap<String, Vec<FnAt>>,
    /// The lines of the items that are there only when the crate is compiled
    /// for its tests.
    tests: Vec<Lines>,
}

type Lines = std::ops::RangeInclusive<usize>;

struct FnAt {
    lines: Lines,
    /// The modules written in the file that it is in, outermost first, each
    /// by where it is among the items of the one before.
    modules: Vec<usize>,
    item: usize,
    /// Where it is in the impl that `item` is.
    method: Option<usize>,
}

impl Parsed {
    fn new(ast: syn::File) -> Self {
        let mut fns = HashMap::new();
        Self::find_fns(&ast.items, &mut vec![], &mut fns);
        let mut tests = Tests(vec![]);
        tests.visit_file(&ast);
        Parsed {
            fns,
            tests: tests.0,
            ast,
        }
    }

    fn find_fns(
        items: &[syn::Item],
        modules: &mut Vec<usize>,
        fns: &mut HashMap<String, Vec<FnAt>>,
    ) {
        let mut add = |sig: &syn::Signature, lines, modules: &[usize], item, method| {
            let at = FnAt {
                lines,
                modules: modules.to_vec(),
                item,
                method,
            };
            fns.entry(sig.ident.to_string()).or_default().push(at);
        };
        for (item, i) in items.iter().enumerate() {
            match i {
                syn::Item::Fn(f) => add(&f.sig, lines(f.span()), modules, item, None),
                syn::Item::Impl(imp) => {
                    for (method, i) in imp.items.iter().enumerate() {
                        if let syn::ImplItem::Fn(f) = i {
                            add(&f.sig, lines(f.span()), modules, item, Some(method));
                        }
                    }
                }
                _ => {}
            }
        }
        for (item, i) in items.iter().enumerate() {
            if let syn::Item::Mod(m) = i
                && let Some((_, inner)) = &m.content
            {
                modules.push(item);
                Self::find_fns(inner, modules, fns);
                modules.pop();
            }
        }
    }

    /// The modules written in the file that hold `at`, outermost first.
    fn modules(&self, at: &FnAt) -> Vec<&syn::ItemMod> {
        let mut items = &self.ast.items;
        let mut out = vec![];
        for m in &at.modules {
            let syn::Item::Mod(m) = &items[*m] else {
                break;
            };
            let Some((_, inner)) = &m.content else {
                break;
            };
            out.push(m);
            items = inner;
        }
        out
    }

    /// The items of the module that `at` is declared in.
    fn module(&self, at: &FnAt) -> &[syn::Item] {
        let inner = self.modules(at).last().and_then(|m| m.content.as_ref());
        inner.map_or(&self.ast.items, |(_, items)| items)
    }

    fn module_names(&self, at: &FnAt) -> Vec<String> {
        let modules = self.modules(at);
        modules.iter().map(|m| m.ident.to_string()).collect()
    }

    /// The function `name` around `line` in a module of the file, or the
    /// method in an impl there, with its body.
    fn fn_block(&self, name: &str, line: u32, method: bool) -> Option<(&FnAt, &syn::Block)> {
        let mut named = self.fns.get(name)?.iter();
        let at =
            named.find(|f| f.method.is_some() == method && f.lines.contains(&(line as usize)))?;
        let block = match (&self.module(at)[at.item], at.method) {
            (syn::Item::Fn(f), None) => &f.block,
            (syn::Item::Impl(imp), Some(m)) => match &imp.items[m] {
                syn::ImplItem::Fn(f) => &f.block,
                _ => return None,
            },
            _ => return None,
        };
        Some((at, block))
    }

    fn only_in_tests(&self, line: u32) -> bool {
        self.tests.iter().any(|t| t.contains(&(line as usize)))
    }
}

fn lines(span: proc_macro2::Span) -> Lines {
    span.start().line..=span.end().line
}

/// Whether `text` may have what [`Tests`] looks for: a `cfg`, then a `(`,
/// then `test`, with only spaces or a comment between them.
fn may_have_tests(text: &str) -> bool {
    text.match_indices("cfg").any(|(at, cfg)| {
        let rest = text[at + cfg.len()..].trim_start();
        let condition = rest.strip_prefix('(').map(str::trim_start);
        let starts = |with: &str| condition.is_some_and(|c| c.starts_with(with));
        rest.starts_with('/') || starts("test") || starts("/")
    })
}

/// See [`Parsed::tests`].
struct Tests(Vec<Lines>);

impl Tests {
    fn look(&mut self, item: &impl Spanned, attrs: &[syn::Attribute]) {
        let only = attrs.iter().any(|a| {
            a.path().is_ident("cfg")
                && a.parse_args::<syn::Ident>()
                    .is_ok_and(|condition| condition == "test")
        });
        if only {
            self.0.push(lines(item.span()));
        }
    }
}

impl<'f> Visit<'f> for Tests {
    fn visit_item_fn(&mut self, f: &'f syn::ItemFn) {
        self.look(f, &f.attrs);
    }
    fn visit_impl_item_fn(&mut self, f: &'f syn::ImplItemFn) {
        self.look(f, &f.attrs);
    }
    fn visit_item_impl(&mut self, i: &'f syn::ItemImpl) {
        self.look(i, &i.attrs);
        syn::visit::visit_item_impl(self, i);
    }
    fn visit_item_mod(&mut self, m: &'f syn::ItemMod) {
        self.look(m, &m.attrs);
        syn::visit::visit_item_mod(self, m);
    }
}

/// `t` with `self` and `Self` renamed to [`SELF`] and [`SELF_TY`], in macro
/// arguments too; `names_ty` becomes true when it has a `Self`.
fn without_self(t: TokenStream, names_ty: &mut bool) -> TokenStream {
    use proc_macro2::{Group, Ident};
    let mut out: Vec<TokenTree> = vec![];
    let mut rest = t.into_iter().peekable();
    while let Some(t) = rest.next() {
        out.push(match t {
            // `self::path` is a module, not the receiver.
            TokenTree::Ident(i)
                if i == "self"
                    && !matches!(rest.peek(), Some(TokenTree::Punct(p)) if p.as_char() == ':') =>
            {
                Ident::new(SELF, i.span()).into()
            }
            TokenTree::Ident(i) if i == "Self" => {
                *names_ty = true;
                Ident::new(SELF_TY, i.span()).into()
            }
            TokenTree::Group(g) => {
                let mut inner = Group::new(g.delimiter(), without_self(g.stream(), names_ty));
                inner.set_span(g.span());
                inner.into()
            }
            t => t,
        });
    }
    out.into_iter().collect()
}

/// The functions that the leaf statement `s` mentions.
fn mentioned(cx: &Cx, s: &llbc::Statement) -> BTreeSet<FunDeclId> {
    let mut out = BTreeSet::new();
    s.visit_once(|f: &FnPtr| {
        out.extend(crate::inst::callee(cx, f).map(|(id, _)| id));
    });
    s.visit_once(|f: &FunDeclId| {
        out.insert(*f);
    });
    // A closure is made where its type is named, and a global is read
    // where it is: either can be what stays in Rust.
    s.visit_once(|t: &TypeDeclId| {
        if let Some(TypeSource::Closure { info }) = cx.k.type_decls.get(*t).map(|t| &t.src) {
            out.insert(info.closure_body.id);
        }
    });
    s.visit_once(|g: &GlobalDeclId| {
        if let Some(g) = cx.k.global_decls.get(*g) {
            g.visit_once(|f: &FunDeclId| {
                out.insert(*f);
            });
        }
    });
    // A generic function may call any method of an impl it is given, or
    // of an impl of a supertrait: the copy made for the types it is given
    // at, where there is one.
    s.visit_once(|g: &GenericArgs| {
        for t in &g.trait_refs {
            let proof = &t.0.skip_binder;
            let mut impls = BTreeSet::new();
            crate::mentions::with_supertraits(cx.k, proof, &mut impls);
            for imp in impls.into_iter().map(|id| &cx.k.trait_impls[id]) {
                for m in &imp.methods {
                    let m = m.skip_binder.id;
                    out.insert(m);
                    out.insert(crate::mentions::copy_of(
                        cx,
                        proof,
                        imp,
                        m,
                        &mut BTreeSet::new(),
                    ));
                }
            }
        }
    });
    out
}

/// The spans of the leaf statements of `b` that are a `hit`, and of the
/// switches on a `scrutinee`.
pub(crate) fn leaf_spans(
    b: &llbc::Block,
    hit: &dyn Fn(&llbc::Statement) -> bool,
    scrutinee: &dyn Fn(&Place) -> bool,
    out: &mut Vec<SpanData>,
) {
    for s in &b.statements {
        match &s.kind {
            llbc::StatementKind::Loop(inner) => leaf_spans(inner, hit, scrutinee, out),
            llbc::StatementKind::Switch { data, branches } => {
                let mut found = false;
                data.scrutinee
                    .dyn_visit_in_body(|p: &Place| found |= scrutinee(p));
                if found {
                    out.push(s.span.data());
                }
                for br in branches {
                    leaf_spans(br, hit, scrutinee, out);
                }
            }
            _ if hit(s) => out.push(s.span.data()),
            _ => {}
        }
    }
}

/// Whether `s` is one of those that end a scope.
fn ends(s: &llbc::Statement) -> bool {
    use llbc::StatementKind as K;
    match &s.kind {
        K::Drop { .. }
        | K::StorageLive(_)
        | K::StorageDead(_)
        | K::Nop
        | K::Return
        | K::Break(_)
        | K::Continue(_) => true,
        K::Assign(p, _) => p.ty.is_unit(),
        _ => false,
    }
}

/// The statements of a body that are within a span.
struct Within<'b> {
    /// In the order they run: those that come before the others (see
    /// [`made_ahead`]), then the rest with the storage markers between them.
    held: Vec<&'b llbc::Statement>,
    /// Where the rest start.
    first: llbc::StatementId,
    /// What follows them in their block.
    after: &'b [llbc::Statement],
    /// The epilogues nested in them.
    epi: Epilogues,
}

/// The epilogues nested in some statements (see [`epilogue`]).
#[derive(Default)]
struct Epilogues {
    /// Their statements.
    ids: BTreeSet<llbc::StatementId>,
    /// The first statement of each.
    starts: Vec<llbc::StatementId>,
}

impl Epilogues {
    /// Adds the epilogue of `b`, which starts at `tail`.
    fn add(&mut self, b: &llbc::Block, tail: usize) {
        self.ids.extend(b.statements[tail..].iter().map(|s| s.id));
        self.starts.extend(b.statements.get(tail).map(|s| s.id));
    }

    fn extend(&mut self, other: Epilogues) {
        self.ids.extend(other.ids);
        self.starts.extend(other.starts);
    }
}

/// See [`Within`]. `leaving` is what [`breaks_that_leave`] finds in the body.
fn region<'b>(
    b: &'b llbc::Block,
    span: InFile,
    leaving: &BTreeSet<llbc::StatementId>,
) -> Result<Within<'b>, String> {
    let mut found: Vec<(&llbc::Block, usize)> = vec![];
    let mut epi = Epilogues::default();
    within(b, span, leaving, &mut found, &mut epi);
    // A switch is not part of the source when all it holds is one branch
    // of an `if` before: the rest of a block whose other branch left it.
    while let [(block, i)] = found[..]
        && let llbc::StatementKind::Switch { branches, .. } = &block.statements[i].kind
        && let mut held = branches.iter().filter(|b| {
            b.statements
                .iter()
                .any(|s| !matches!(s.kind, llbc::StatementKind::Nop))
        })
        && let (Some(branch), None) = (held.next(), held.next())
    {
        found.clear();
        epi = Epilogues::default();
        epi.add(branch, epilogue(branch, span, leaving));
        within(branch, span, leaving, &mut found, &mut epi);
    }
    let Some((block, _)) = found.first() else {
        return Err("no statement of the body is within it".into());
    };
    let own = found.iter().take_while(|(b, _)| b.id == block.id).count();
    let (outer, inner) = found.split_at(own);
    let (ahead, range) = consecutive(block, outer.iter().map(|(_, i)| *i), span)?;
    let mut held: Vec<&llbc::Statement> = ahead.iter().map(|i| &block.statements[*i]).collect();
    held.extend(&block.statements[range.clone()]);
    let first = block.statements[range.start].id;
    let Some((body, _)) = inner.first() else {
        let after = &block.statements[range.end..];
        return Ok(Within {
            held,
            first,
            after,
            epi,
        });
    };
    // The first `?` of a block has the rest of the block in a loop that
    // its error leaves, and that runs once: what the statements start
    // with is before the loop, and what they end with is how it starts.
    let between = |stmts: &[llbc::Statement]| stmts.iter().all(marker);
    let entered = block.statements[range.end..].iter().position(|s| {
        matches!(&s.kind, llbc::StatementKind::Loop(l)
            if l.id == body.id && llbc_diverges(&l.statements) && !goes_on(l, 0))
    });
    let different = || "its statements are in different blocks".to_string();
    let entered = entered.ok_or_else(different)?;
    if inner.iter().any(|(b, _)| b.id != body.id)
        || !between(&block.statements[range.end..range.end + entered])
    {
        return Err(different());
    }
    let (ahead, range) = consecutive(body, inner.iter().map(|(_, i)| *i), span)?;
    if !ahead.is_empty() || !between(&body.statements[..range.start]) {
        return Err("its statements are not consecutive".into());
    }
    held.extend(&body.statements[..range.end]);
    let after = &body.statements[range.end..];
    Ok(Within {
        held,
        first,
        after,
        epi,
    })
}

/// Whether `s` only says where a local's storage starts or ends.
fn marker(s: &llbc::Statement) -> bool {
    matches!(
        s.kind,
        llbc::StatementKind::StorageLive(_)
            | llbc::StatementKind::StorageDead(_)
            | llbc::StatementKind::Nop
    )
}

/// The statements `found` of `block` as a range of it, with the storage
/// markers between them, and those of them that come before the range (see
/// [`made_ahead`]).
fn consecutive(
    block: &llbc::Block,
    found: impl Iterator<Item = usize>,
    span: InFile,
) -> Result<(Vec<usize>, std::ops::Range<usize>), String> {
    let held: BTreeSet<usize> = found.collect();
    let lo = held.first().copied().unwrap_or(0);
    let hi = held.last().copied().unwrap_or(0);
    let apart = |i: &usize| {
        !held.contains(i)
            // What a macro such as `vec!` does has its span in std.
            && block.statements[*i].span.data().file_id == span.0
            && !marker(&block.statements[*i])
    };
    let Some(gap) = (lo..=hi).rfind(apart) else {
        return Ok((vec![], lo..hi + 1));
    };
    let ahead: Vec<usize> = held.range(..gap).copied().collect();
    if !made_ahead(block, &ahead, lo..gap + 1) {
        return Err("its statements are not consecutive".into());
    }
    let start = held.range(gap..).next().copied().unwrap_or(hi);
    Ok((ahead, start..hi + 1))
}

/// Whether the statements `ahead` of `block` run as well after the others
/// in `before`, where the compiler put them: as it does what makes a
/// constant, such as `&[]`, before what the statement it is in follows. Each
/// only gives a local a value made of constants and of locals the ones
/// before it set, and nothing between them names those locals.
fn made_ahead(block: &llbc::Block, ahead: &[usize], before: std::ops::Range<usize>) -> bool {
    let mut set: BTreeSet<LocalId> = BTreeSet::new();
    for &i in ahead {
        let llbc::StatementKind::Assign(to, value) = &block.statements[i].kind else {
            return false;
        };
        let PlaceKind::Local(to) = to.kind else {
            return false;
        };
        if !matches!(
            &**value,
            Rvalue::Use(..) | Rvalue::Ref { .. } | Rvalue::Aggregate(..) | Rvalue::Repeat { .. }
        ) {
            return false;
        }
        let mut own = true;
        value.dyn_visit_in_body(|l: &LocalId| own &= set.contains(l));
        if !own {
            return false;
        }
        set.insert(to);
    }
    let others = before.filter(|i| !ahead.contains(i));
    let mut named = false;
    for i in others {
        block.statements[i].dyn_visit_in_body(|l: &LocalId| named |= set.contains(l));
    }
    !named
}

/// The outermost statements of `b` within `span`. Charon can give a loop
/// a span that covers the whole function, so a loop or switch is within
/// when every statement nested in it is.
fn within<'b>(
    b: &'b llbc::Block,
    span: InFile,
    leaving: &BTreeSet<llbc::StatementId>,
    out: &mut Vec<(&'b llbc::Block, usize)>,
    epi: &mut Epilogues,
) {
    for (i, s) in b.statements.iter().enumerate() {
        if leaves_inside(s, span, leaving, epi) {
            out.push((b, i));
            continue;
        }
        match &s.kind {
            llbc::StatementKind::Loop(inner) => within(inner, span, leaving, out, epi),
            llbc::StatementKind::Switch { branches, .. } => {
                for br in branches {
                    within(br, span, leaving, out, epi);
                }
            }
            _ => {}
        }
    }
}

/// Whether `s` is within `span`: by its own span if it is a leaf, else by
/// those of the leaves nested in it, of which it has at least one. Storage
/// markers, which can have no span, don't count, and neither does the
/// epilogue of a `return` (see [`epilogue`]), which is added to `epi`, nor a
/// jump of a loop that is itself within, whose span can end where the function
/// does.
fn leaves_inside(
    s: &llbc::Statement,
    span: InFile,
    leaving: &BTreeSet<llbc::StatementId>,
    epi: &mut Epilogues,
) -> bool {
    struct Inside<'a> {
        span: InFile,
        leaving: &'a BTreeSet<llbc::StatementId>,
        epi: Epilogues,
        leaves: usize,
    }
    impl Inside<'_> {
        fn block(&mut self, b: &llbc::Block, loops: usize) -> bool {
            let tail = epilogue(b, self.span, self.leaving);
            for s in &b.statements[..tail] {
                if !self.stmt(s, loops) {
                    return false;
                }
            }
            self.epi.add(b, tail);
            true
        }

        fn stmt(&mut self, s: &llbc::Statement, loops: usize) -> bool {
            match &s.kind {
                llbc::StatementKind::Loop(b) => self.block(b, loops + 1),
                llbc::StatementKind::Switch { branches, .. } => {
                    branches.iter().all(|b| self.block(b, loops))
                }
                llbc::StatementKind::Break(n) | llbc::StatementKind::Continue(n) if *n < loops => {
                    true
                }
                llbc::StatementKind::Break(_) if self.leaving.contains(&s.id) => {
                    self.epi.ids.insert(s.id);
                    self.epi.starts.push(s.id);
                    true
                }
                llbc::StatementKind::StorageLive(_)
                | llbc::StatementKind::StorageDead(_)
                | llbc::StatementKind::Nop => true,
                _ => {
                    self.leaves += 1;
                    inside(&s.span.data(), self.span)
                }
            }
        }
    }
    let mut inside = Inside {
        span,
        leaving,
        epi: Epilogues::default(),
        leaves: 0,
    };
    let ok = inside.stmt(s, 0) && inside.leaves > 0;
    if ok {
        epi.extend(inside.epi);
    }
    ok
}

/// Adds to `out` each `break` of `b` to a loop that only an epilogue
/// follows (see [`epilogue`]): a `return` in all but name. `follows` says
/// whether only one follows `b`, and `loops` the same of each loop around
/// it, the innermost last.
fn breaks_that_leave(
    b: &llbc::Block,
    follows: bool,
    loops: &mut Vec<bool>,
    out: &mut BTreeSet<llbc::StatementId>,
) {
    let quiet = |s: &llbc::Statement| {
        matches!(s.kind, llbc::StatementKind::Drop { .. })
            || marker(s)
            || sets_drop_flag(&s.kind)
            || only_drops(s)
    };
    for (i, s) in b.statements.iter().enumerate() {
        let after = || match b.statements[i + 1..].split_last() {
            Some((last, rest)) if matches!(last.kind, llbc::StatementKind::Return) => {
                rest.iter().all(quiet)
            }
            _ => follows && b.statements[i + 1..].iter().all(quiet),
        };
        match &s.kind {
            llbc::StatementKind::Break(n) => {
                if loops.iter().rev().nth(*n).is_some_and(|leaves| *leaves) {
                    out.insert(s.id);
                }
            }
            llbc::StatementKind::Loop(inner) => {
                loops.push(after());
                breaks_that_leave(inner, false, loops, out);
                loops.pop();
            }
            llbc::StatementKind::Switch { branches, .. } => {
                let follows = after();
                for branch in branches {
                    breaks_that_leave(branch, follows, loops, out);
                }
            }
            _ => {}
        }
    }
}

/// Whether a statement of `b` within `span` assigns the function's result.
fn sets_result(b: &llbc::Block, span: InFile) -> bool {
    let mut found = false;
    for s in &b.statements {
        each_stmt(s, &mut |s| {
            let dest = match &s.kind {
                llbc::StatementKind::Assign(p, _) => p,
                llbc::StatementKind::Call { dest, .. } => dest,
                _ => return,
            };
            found |= matches!(dest.kind, PlaceKind::Local(l) if l.index() == 0)
                && inside(&s.span.data(), span);
        });
    }
    found
}

/// Whether `s` is a call of a function that never returns.
fn never_returns(s: &llbc::Statement) -> bool {
    match &s.kind {
        llbc::StatementKind::Call { dest, .. } => matches!(dest.ty.kind(), TyKind::Never),
        llbc::StatementKind::Panic { .. } => true,
        _ => false,
    }
}

/// Whether `s`, a switch that [`only_drops`], reads one of `flags`.
fn reads_flag_of(s: &llbc::Statement, flags: &BTreeSet<LocalId>) -> bool {
    let mut reads = false;
    if !flags.is_empty() && matches!(s.kind, llbc::StatementKind::Switch { .. }) {
        s.dyn_visit_in_body(|l: &LocalId| reads |= flags.contains(l));
    }
    reads
}

/// Whether the local a statement assigns has a name in the source.
fn is_named(body: &llbc::ExprBody, s: &llbc::StatementKind) -> bool {
    matches!(s, llbc::StatementKind::Assign(p, _)
        if matches!(p.kind, PlaceKind::Local(l) if body.locals.locals[l].name.is_some()))
}

/// Whether a statement only sets a local `bool` to a constant, as those that
/// track whether a local still needs its drop do.
fn sets_drop_flag(s: &llbc::StatementKind) -> bool {
    matches!(s, llbc::StatementKind::Assign(flag, value)
        if matches!(flag.kind, PlaceKind::Local(l) if l.index() != 0)
            && matches!(flag.ty.kind(), TyKind::Scalar(ScalarTy::Bool))
            && matches!(**value, Rvalue::Use(Operand::Const(_), _)))
}

/// Whether `s` is a switch that does nothing but drop: what a function does
/// with a value it may have given away, when it has a flag that says whether
/// it still owns it, or the value says what is left of it.
fn only_drops(s: &llbc::Statement) -> bool {
    let llbc::StatementKind::Switch { branches, .. } = &s.kind else {
        return false;
    };
    let quiet = |s: &llbc::Statement| {
        matches!(s.kind, llbc::StatementKind::Drop { .. })
            || marker(s)
            || sets_drop_flag(&s.kind)
            || only_drops(s)
    };
    branches.iter().all(|b| b.statements.iter().all(quiet))
}

/// The places that `s` drops, which is a drop or a switch that
/// [`only_drops`].
fn dropped_by<'s>(s: &'s llbc::Statement, out: &mut Vec<&'s Place>) {
    match &s.kind {
        llbc::StatementKind::Drop { place, .. } => out.push(place),
        llbc::StatementKind::Switch { branches, .. } => {
            let stmts = branches.iter().flat_map(|b| &b.statements);
            stmts.for_each(|s| dropped_by(s, out));
        }
        _ => {}
    }
}

/// Whether `a` and `b`, each a drop or a switch that [`only_drops`], drop
/// the same places when the same holds.
fn drops_the_same(a: &llbc::Statement, b: &llbc::Statement) -> bool {
    use llbc::StatementKind as K;
    match (&a.kind, &b.kind) {
        (K::Drop { place: a, .. }, K::Drop { place: b, .. }) => a == b,
        (
            K::Switch {
                data: on_a,
                branches: a,
            },
            K::Switch {
                data: on_b,
                branches: b,
            },
        ) => {
            fn drops(b: &llbc::Block) -> impl Iterator<Item = &llbc::Statement> {
                let is_drop =
                    |s: &&llbc::Statement| matches!(s.kind, K::Drop { .. } | K::Switch { .. });
                b.statements.iter().filter(is_drop)
            }
            on_a == on_b
                && a.len() == b.len()
                && a.iter().zip(b).all(|(a, b)| {
                    drops(a).count() == drops(b).count()
                        && drops(a).zip(drops(b)).all(|(a, b)| drops_the_same(a, b))
                })
        }
        _ => false,
    }
}

/// Where the epilogue of `b` starts: the statements after a `return` in
/// the source that drop the function's locals and return, which are
/// outside the statement that returns. Lowering leaves them out, since
/// the ported function returns when its outline says the statement did.
/// One can end with a `break` that is among `leaving` (see
/// [`breaks_that_leave`]) to the rest of it.
fn epilogue(b: &llbc::Block, span: InFile, leaving: &BTreeSet<llbc::StatementId>) -> usize {
    let leaves = |s: &llbc::Statement| match s.kind {
        llbc::StatementKind::Return => true,
        llbc::StatementKind::Break(_) => leaving.contains(&s.id),
        _ => false,
    };
    if !b.statements.last().is_some_and(leaves) {
        return b.statements.len();
    }
    let in_epilogue = |s: &llbc::Statement| {
        let mut all = true;
        each_stmt(s, &mut |s| {
            all &= matches!(s.kind, llbc::StatementKind::Switch { .. })
                || !inside(&s.span.data(), span);
        });
        all && match &s.kind {
            llbc::StatementKind::Return
            | llbc::StatementKind::Break(_)
            | llbc::StatementKind::Drop { .. }
            | llbc::StatementKind::StorageLive(_)
            | llbc::StatementKind::StorageDead(_)
            | llbc::StatementKind::Nop => true,
            kind => sets_drop_flag(kind) || only_drops(s),
        }
    };
    b.statements
        .iter()
        .rposition(|s| !in_epilogue(s))
        .map_or(0, |last| last + 1)
}

/// What statements do to locals, other than read them. What they do through
/// a reference a local holds is not done to the local.
#[derive(Default)]
struct Changes {
    /// Assigned, in whole or in part.
    set: BTreeSet<usize>,
    /// Assigned as a whole.
    set_whole: BTreeSet<usize>,
    moved: BTreeSet<usize>,
    moved_in_part: BTreeSet<usize>,
    /// Borrowed mutably.
    borrowed: BTreeSet<usize>,
}

impl Changes {
    fn of(stmts: &[&llbc::Statement]) -> Self {
        let root = |p: &Place| -> Option<usize> {
            let mut p = p;
            loop {
                match &p.kind {
                    PlaceKind::Local(l) => return Some(l.index()),
                    PlaceKind::Projection(proj) => {
                        if matches!(proj.1, ProjectionElem::Deref)
                            && matches!(proj.0.ty.kind(), TyKind::Ref(..))
                        {
                            return None;
                        }
                        p = &proj.0;
                    }
                    PlaceKind::Global(_) => return None,
                }
            }
        };
        let mut out = Changes::default();
        for s in stmts {
            each_stmt(s, &mut |s| {
                let p = match &s.kind {
                    llbc::StatementKind::Assign(p, _) => p,
                    llbc::StatementKind::Call { dest, .. } => dest,
                    _ => return,
                };
                out.set.extend(root(p));
                if let PlaceKind::Local(l) = p.kind {
                    out.set_whole.insert(l.index());
                }
            });
            s.dyn_visit_in_body(|r: &Rvalue| match r {
                Rvalue::Ref { place, kind, .. }
                    if !matches!(kind, BorrowKind::Shared | BorrowKind::Shallow) =>
                {
                    out.borrowed.extend(root(place));
                }
                Rvalue::RawPtr { place, .. } => out.borrowed.extend(root(place)),
                _ => {}
            });
            s.dyn_visit_in_body(|o: &Operand| {
                if let Operand::Move(p) = o {
                    out.moved.extend(root(p));
                    if !matches!(p.kind, PlaceKind::Local(_)) {
                        out.moved_in_part.extend(root(p));
                    }
                }
            });
        }
        out
    }
}

/// Applies `f` to `s` and each statement nested in it.
/// Runs `f` on every statement of `b`, nested ones included.
pub(crate) fn each_in(b: &llbc::Block, f: &mut dyn FnMut(&llbc::Statement)) {
    for s in &b.statements {
        each_stmt(s, f);
    }
}

fn each_stmt(s: &llbc::Statement, f: &mut dyn FnMut(&llbc::Statement)) {
    f(s);
    let blocks: Vec<&llbc::Block> = match &s.kind {
        llbc::StatementKind::Loop(b) => vec![b],
        llbc::StatementKind::Switch { branches, .. } => branches.iter().collect(),
        _ => vec![],
    };
    for b in blocks {
        for s in &b.statements {
            each_stmt(s, f);
        }
    }
}

/// `(line, column)`, 1-based lines and 0-based columns in characters, as
/// both Charon and `proc_macro2` count.
type Loc = (usize, usize);
type InFile = (FileId, Loc, Loc);

fn syn_span(s: proc_macro2::Span) -> (Loc, Loc) {
    let (b, e) = (s.start(), s.end());
    ((b.line, b.column), (e.line, e.column))
}

fn start(s: proc_macro2::Span) -> Loc {
    syn_span(s).0
}

fn inside(d: &SpanData, (file, lo, hi): InFile) -> bool {
    if d.file_id != file {
        return false;
    }
    let b = (d.beg.line as usize, d.beg.col as usize);
    let e = (d.end.line as usize, d.end.col as usize);
    lo <= b && e <= hi
}

fn contains((lo, hi): (Loc, Loc), d: &SpanData) -> bool {
    inside(d, (d.file_id, lo, hi))
}

/// Where each statement of a block is, and where the block is.
type BlockSpans = (Vec<(Loc, Loc)>, (Loc, Loc));

/// The outermost blocks of a statement, outside closures, `async` blocks and
/// nested items, which run apart from it, each with where it is. The body of
/// a match arm that is not a block counts as a block of that one expression.
#[derive(Default)]
struct Blocks(Vec<(Vec<syn::Stmt>, (Loc, Loc))>);

impl<'s> Visit<'s> for Blocks {
    fn visit_block(&mut self, b: &'s syn::Block) {
        self.0.push((b.stmts.clone(), syn_span(b.span())));
    }
    fn visit_arm(&mut self, a: &'s syn::Arm) {
        if let Some((_, guard)) = &a.guard {
            self.visit_expr(guard);
        }
        match &*a.body {
            syn::Expr::Block(b) if b.label.is_none() => self.visit_block(&b.block),
            e => {
                let only = vec![syn::Stmt::Expr(e.clone(), None)];
                self.0.push((only, syn_span(e.span())));
            }
        }
    }
    fn visit_expr_closure(&mut self, _: &'s syn::ExprClosure) {}
    fn visit_expr_async(&mut self, _: &'s syn::ExprAsync) {}
    fn visit_item(&mut self, _: &'s syn::Item) {}
}

/// How a statement can leave the function or the loops around it.
#[derive(Default)]
struct Scan {
    returns: bool,
    /// It has a `?`.
    tries: bool,
    /// Why control can leave the statement other than by finishing or
    /// returning, if it can.
    leaves: Option<&'static str>,
    loops: usize,
}

impl Scan {
    fn in_loop(&mut self, f: impl FnOnce(&mut Self)) {
        self.loops += 1;
        f(self);
        self.loops -= 1;
    }
}

impl<'s> Visit<'s> for Scan {
    fn visit_expr_return(&mut self, e: &'s syn::ExprReturn) {
        self.returns = true;
        syn::visit::visit_expr_return(self, e);
    }
    fn visit_expr_try(&mut self, e: &'s syn::ExprTry) {
        self.tries = true;
        syn::visit::visit_expr_try(self, e);
    }
    fn visit_expr_await(&mut self, _: &'s syn::ExprAwait) {
        self.leaves.get_or_insert("it awaits");
    }
    fn visit_expr_yield(&mut self, _: &'s syn::ExprYield) {
        self.leaves.get_or_insert("it yields");
    }
    fn visit_expr_break(&mut self, e: &'s syn::ExprBreak) {
        if e.label.is_some() || self.loops == 0 {
            self.leaves.get_or_insert("a `break` leaves it");
        }
        syn::visit::visit_expr_break(self, e);
    }
    fn visit_expr_continue(&mut self, e: &'s syn::ExprContinue) {
        if e.label.is_some() || self.loops == 0 {
            self.leaves.get_or_insert("a `continue` leaves it");
        }
    }
    fn visit_expr_for_loop(&mut self, e: &'s syn::ExprForLoop) {
        self.visit_expr(&e.expr);
        self.in_loop(|s| s.visit_block(&e.body));
    }
    fn visit_expr_while(&mut self, e: &'s syn::ExprWhile) {
        self.visit_expr(&e.cond);
        self.in_loop(|s| s.visit_block(&e.body));
    }
    fn visit_expr_loop(&mut self, e: &'s syn::ExprLoop) {
        self.in_loop(|s| s.visit_block(&e.body));
    }
    fn visit_macro(&mut self, m: &'s syn::Macro) {
        // A macro's tokens are not parsed; one that may leave is not outlined.
        let leaves = m.tokens.clone().into_iter().any(|t| match t {
            proc_macro2::TokenTree::Ident(i) => {
                ["return", "break", "continue", "await", "yield"].contains(&i.to_string().as_str())
            }
            proc_macro2::TokenTree::Punct(p) => p.as_char() == '?',
            _ => false,
        });
        if leaves {
            self.leaves.get_or_insert("a macro in it may leave it");
        }
    }
    fn visit_expr_closure(&mut self, _: &'s syn::ExprClosure) {}
    fn visit_expr_async(&mut self, _: &'s syn::ExprAsync) {}
    fn visit_item(&mut self, _: &'s syn::Item) {}
}

/// Reads each parameter the outline borrows through its reference where it is
/// compared, borrowed or given to a macro, as none of those does that by
/// itself.
struct Reads<'p>(Vec<&'p Param>);

impl Reads<'_> {
    fn read(&self, e: &mut syn::Expr) {
        let syn::Expr::Path(p) = &*e else { return };
        let Some(name) = p.path.get_ident() else {
            return;
        };
        let borrowed = self.0.iter().any(|p| {
            matches!(p.pass, Pass::Borrow(_))
                && (name == &p.name || p.name == SELF && name == "self")
        });
        if borrowed {
            *e = syn::parse_quote!((*#e));
        }
    }
}

/// The names a pattern binds.
struct Bound(BTreeSet<String>);

impl Visit<'_> for Bound {
    fn visit_pat_ident(&mut self, p: &syn::PatIdent) {
        self.0.insert(p.ident.to_string());
        syn::visit::visit_pat_ident(self, p);
    }
}

impl VisitMut for Reads<'_> {
    fn visit_expr_reference_mut(&mut self, r: &mut syn::ExprReference) {
        syn::visit_mut::visit_expr_reference_mut(self, r);
        self.read(&mut r.expr);
    }
    fn visit_expr_closure_mut(&mut self, c: &mut syn::ExprClosure) {
        let mut own = Bound(BTreeSet::new());
        for p in &c.inputs {
            own.visit_pat(p);
        }
        let outer = self.0.iter().copied();
        let mut inner = Reads(outer.filter(|p| !own.0.contains(&p.name)).collect());
        inner.visit_expr_mut(&mut c.body);
    }
    fn visit_expr_binary_mut(&mut self, b: &mut syn::ExprBinary) {
        use syn::BinOp;
        syn::visit_mut::visit_expr_binary_mut(self, b);
        if matches!(
            b.op,
            BinOp::Eq(_) | BinOp::Ne(_) | BinOp::Lt(_) | BinOp::Le(_) | BinOp::Gt(_) | BinOp::Ge(_)
        ) {
            self.read(&mut b.left);
            self.read(&mut b.right);
        }
    }
    /// The arguments of a macro that takes a list of expressions, as
    /// `assert_eq!` does: what it does with each is its own, and it may
    /// compare them, so one that is a borrowed parameter alone is read.
    fn visit_macro_mut(&mut self, m: &mut syn::Macro) {
        let list = syn::punctuated::Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated;
        let Ok(mut args) = m.parse_body_with(list) else {
            return;
        };
        for arg in &mut args {
            self.visit_expr_mut(arg);
            self.read(arg);
        }
        m.tokens = args.to_token_stream();
    }
    fn visit_item_mut(&mut self, _: &mut syn::Item) {}
}

/// Rewrites each `return e` of a statement to `return Some(e)`, or each
/// `return` to `return true` in a function with no result, or to `return
/// None` when the statements set locals to give back. In a function with a
/// `Result` it is the `Ok` that changes so.
struct Rewrite {
    unit: bool,
    sets: bool,
    result: bool,
}

impl VisitMut for Rewrite {
    fn visit_expr_mut(&mut self, e: &mut syn::Expr) {
        syn::visit_mut::visit_expr_mut(self, e);
        if let syn::Expr::Return(r) = e {
            let inner: syn::Expr = r.expr.take().map_or_else(|| syn::parse_quote!(()), |x| *x);
            let value: syn::Expr = match (self.result, self.unit) {
                (false, true) if self.sets => syn::parse_quote!(::core::option::Option::None),
                (true, true) if self.sets => {
                    syn::parse_quote!((#inner).map(|()| ::core::option::Option::None))
                }
                (false, true) => syn::parse_quote!(true),
                (false, false) => syn::parse_quote!(::core::option::Option::Some(#inner)),
                (true, true) => syn::parse_quote!((#inner).map(|()| true)),
                (true, false) => syn::parse_quote!((#inner).map(::core::option::Option::Some)),
            };
            r.expr = Some(Box::new(value));
        }
    }
    fn visit_expr_closure_mut(&mut self, _: &mut syn::ExprClosure) {}
    fn visit_expr_async_mut(&mut self, _: &mut syn::ExprAsync) {}
    fn visit_item_mut(&mut self, _: &mut syn::Item) {}
}
