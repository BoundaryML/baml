//! An outline that only reads some fields of a struct takes those, not the
//! struct: BAML keeps a struct of its own that way, where passing one that
//! can't cross by value would make it a handle.

use super::{Param, Pass, mentions_word};
use crate::boundary::{decl_field, field_of};
use crate::cx::{Adt, Cx};
use charon_lib::ast::llbc_ast as llbc;
use charon_lib::ast::{
    BodyVisitable, BorrowKind, FieldId, Operand, Place, PlaceKind, ProjectionElem, RefKind, Rvalue,
    Ty, TyKind, TypeDeclId,
};
use proc_macro2::{Group, Ident, Spacing, TokenStream, TokenTree};
use std::collections::BTreeMap;

/// The fields that lead from a parameter to a part of it.
pub(super) type Path = Vec<(TypeDeclId, FieldId)>;

/// The local `p` is in, and the fields that lead from it to `p` or to what
/// `p` is a part of: those of structs, up to the first step that is none.
pub(super) fn path_in(cx: &Cx, p: &Place) -> Option<(usize, Path)> {
    let mut elems = vec![];
    let mut at = p;
    let local = loop {
        match &at.kind {
            PlaceKind::Local(l) => break l.index(),
            PlaceKind::Global(_) => return None,
            PlaceKind::Projection(inner) => {
                elems.push((&inner.0.ty, &inner.1));
                at = &inner.0;
            }
        }
    };
    let mut fields = vec![];
    for (of, elem) in elems.into_iter().rev() {
        match (elem, cx.adt_of(of)) {
            (ProjectionElem::Deref, _) if fields.is_empty() => {}
            (ProjectionElem::Field(None, f), Some((Adt::Struct(_), r))) => {
                fields.push((r.id, *f));
            }
            _ => break,
        }
    }
    Some((local, fields))
}

/// `params` and `source` with each struct whose every use in `source` is of
/// a field replaced by those fields; `None` when there is no such struct.
/// `taken` is what `source` compiles to. A field the statements write is
/// borrowed mutably, apart from the others.
pub(super) fn split(
    cx: &Cx,
    params: &[Param],
    source: &TokenStream,
    taken: &[&llbc::Statement],
) -> Option<(Vec<Param>, TokenStream)> {
    let text = source.to_string();
    let mut out = vec![];
    let mut source = source.clone();
    let mut any = false;
    for p in params {
        let splits = matches!(p.pass, Pass::Value | Pass::Borrow(_));
        let found = splits
            .then(|| {
                let mut paths = Paths {
                    cx,
                    param: p,
                    changed: Changed::of(cx, taken, p.local)?,
                    found: BTreeMap::new(),
                };
                let source = paths.rewrite(source.clone())?;
                let new = |p: &Param| mentions_word(&text, &p.name);
                (paths.apart() && !paths.found.values().any(new)).then_some((paths.found, source))
            })
            .flatten();
        match found {
            Some((found, rewritten)) if !found.is_empty() => {
                out.extend(found.into_values());
                source = rewritten;
                any = true;
            }
            _ => out.push(p.clone()),
        }
    }
    any.then_some((out, source))
}

/// Whether one of two paths leads to a part of what the other leads to, or
/// to the same.
pub(super) fn overlap(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

/// The fields of a local that statements write: assign, borrow mutably, or
/// do so to a part of.
struct Changed {
    written: Vec<Path>,
}

impl Changed {
    /// `None` when `stmts` write `local` as a whole, or move any of it.
    fn of(cx: &Cx, stmts: &[&llbc::Statement], local: usize) -> Option<Self> {
        let path =
            |p: &Place| path_in(cx, p).and_then(|(l, fields)| (l == local).then_some(fields));
        let mut written = vec![];
        let mut moved = false;
        for s in stmts {
            s.dyn_visit_in_body(|s: &llbc::Statement| match &s.kind {
                llbc::StatementKind::Assign(p, _) => written.extend(path(p)),
                llbc::StatementKind::Call { dest, .. } => written.extend(path(dest)),
                _ => {}
            });
            s.dyn_visit_in_body(|r: &Rvalue| match r {
                Rvalue::Ref { place, kind, .. }
                    if !matches!(kind, BorrowKind::Shared | BorrowKind::Shallow) =>
                {
                    written.extend(path(place));
                }
                Rvalue::RawPtr { place, .. } => written.extend(path(place)),
                _ => {}
            });
            s.dyn_visit_in_body(|o: &Operand| {
                if let Operand::Move(p) = o
                    && matches!(p.kind, PlaceKind::Projection(_))
                {
                    moved |= path(p).is_some();
                }
            });
        }
        (!moved && written.iter().all(|w| !w.is_empty())).then_some(Changed { written })
    }
}

struct Paths<'p, 'c, 'a> {
    cx: &'c Cx<'a>,
    param: &'p Param,
    changed: Changed,
    /// By path, what takes the parameter's place.
    found: BTreeMap<Path, Param>,
}

impl Paths<'_, '_, '_> {
    /// `t` with each path from the parameter replaced; `None` when the
    /// parameter is used in another way.
    fn rewrite(&mut self, t: TokenStream) -> Option<TokenStream> {
        let tokens: Vec<TokenTree> = t.into_iter().collect();
        let mut out: Vec<TokenTree> = vec![];
        let mut i = 0;
        while i < tokens.len() {
            match &tokens[i] {
                TokenTree::Group(g) => {
                    let mut inner = Group::new(g.delimiter(), self.rewrite(g.stream())?);
                    inner.set_span(g.span());
                    out.push(inner.into());
                }
                // `format!("{name}")`.
                TokenTree::Literal(l)
                    if l.to_string().contains('{')
                        && mentions_word(&l.to_string(), &self.param.name) =>
                {
                    return None;
                }
                TokenTree::Ident(name)
                    if name == self.param.rust_name() && !is_member(&tokens[..i]) =>
                {
                    let (path, ty, len) = self.path(&tokens[i + 1..])?;
                    i += len;
                    let (name, by_ref) = self.take(path, ty);
                    let name = Ident::new(&name, proc_macro2::Span::call_site());
                    out.extend(if by_ref {
                        quote::quote!((*#name))
                    } else {
                        quote::quote!(#name)
                    });
                }
                t => out.push(t.clone()),
            }
            i += 1;
        }
        Some(out.into_iter().collect())
    }

    /// The longest path of struct fields that `tokens` start with, the type
    /// of what it leads to, and how many tokens it is.
    fn path(&self, tokens: &[TokenTree]) -> Option<(Path, Ty, usize)> {
        let mut path = vec![];
        let mut ty = self.param.ty.clone();
        let mut len = 0;
        while let [TokenTree::Punct(dot), name, rest @ ..] = &tokens[len..]
            && dot.as_char() == '.'
            && dot.spacing() == Spacing::Alone
            && let Some((Adt::Struct(_), r)) = self.cx.adt_of(&ty)
            && !is_call(rest)
        {
            let name = name.to_string();
            let Some(f) = (0..)
                .map(FieldId::new)
                .map_while(|f| Some((f, decl_field(self.cx, r.id, None, f)?)))
                .find(|(f, decl): &(FieldId, &charon_lib::ast::Field)| {
                    let name = name.trim_start_matches("r#");
                    decl.name == name || (decl.is_positional && f.index().to_string() == name)
                })
                .map(|(f, _)| f)
            else {
                break;
            };
            ty = field_of(self.cx, &r, None, f)?;
            path.push((r.id, f));
            len += 2;
        }
        (!path.is_empty()).then_some((path, ty, len))
    }

    /// Whether each field the statements write has a parameter of its own:
    /// one that no other parameter is a part of, or has as a part.
    fn apart(&self) -> bool {
        let paths = || self.found.keys();
        let lone = |w: &Path| paths().filter(|p| overlap(p, w)).count() == 1;
        let written = |p: &&Path| self.changed.written.iter().any(|w| overlap(p, w));
        self.changed.written.iter().all(lone) && paths().filter(written).all(lone)
    }

    /// The name of the parameter for what `path` leads to, of type `ty`, and
    /// whether it is a reference to that.
    fn take(&mut self, path: Path, ty: Ty) -> (String, bool) {
        let written = self.changed.written.iter().any(|w| overlap(&path, w));
        let by_value = !written && (matches!(ty.kind(), TyKind::Ref(..)) || self.cx.is_copy(&ty));
        let pass = if written {
            Pass::Borrow(RefKind::Mut)
        } else if by_value {
            Pass::Value
        } else {
            Pass::Borrow(RefKind::Shared)
        };
        let names: Vec<String> = std::iter::once(self.param.name.clone())
            .chain(path.iter().map(|(id, f)| self.cx.field_name(*id, None, *f)))
            .collect();
        let name = names.join("_");
        self.found.entry(path.clone()).or_insert(Param {
            local: self.param.local,
            fields: path,
            name: name.clone(),
            ty,
            pass,
            whole: true,
            apart: true,
        });
        (name, !by_value)
    }
}

/// Whether what follows `before` is a field or a method.
fn is_member(before: &[TokenTree]) -> bool {
    let dot = |t: &TokenTree| matches!(t, TokenTree::Punct(p) if p.as_char() == '.');
    match before {
        // `..name` is a range's end.
        [.., range, last] if dot(last) => !dot(range),
        [last] => dot(last),
        _ => false,
    }
}

/// Whether a name with `rest` after it is that of a method.
fn is_call(rest: &[TokenTree]) -> bool {
    use proc_macro2::Delimiter::Parenthesis;
    match rest.first() {
        Some(TokenTree::Group(g)) => g.delimiter() == Parenthesis,
        Some(TokenTree::Punct(p)) => p.as_char() == ':',
        _ => false,
    }
}
