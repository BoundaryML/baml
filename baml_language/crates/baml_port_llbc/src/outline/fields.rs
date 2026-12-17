//! An outline that only reads some fields of a struct takes those, not the
//! struct: BAML keeps a struct of its own that way, where passing one that
//! can't cross by value would make it a handle.

use super::{Param, Pass, mentions_word};
use crate::boundary::{decl_field, field_of};
use crate::cx::{Adt, Cx};
use charon_lib::ast::llbc_ast as llbc;
use charon_lib::ast::{
    BodyVisitable, BorrowKind, FieldId, Operand, Place, PlaceKind, RefKind, Rvalue, Ty, TyKind,
    TypeDeclId,
};
use proc_macro2::{Group, Ident, Spacing, TokenStream, TokenTree};
use std::collections::{BTreeMap, BTreeSet};

/// The fields that lead from a parameter to a part of it.
type Path = Vec<(TypeDeclId, FieldId)>;

/// `params` and `source` with each struct whose every use in `source` reads a
/// field replaced by those fields; `None` when there is no such struct.
/// `taken` is what `source` compiles to.
pub(super) fn split(
    cx: &Cx,
    params: &[Param],
    source: &TokenStream,
    taken: &[&llbc::Statement],
) -> Option<(Vec<Param>, TokenStream)> {
    let changed = changed(taken);
    let text = source.to_string();
    let mut out = vec![];
    let mut source = source.clone();
    let mut any = false;
    for p in params {
        let reads = matches!(p.pass, Pass::Value | Pass::Borrow(RefKind::Shared));
        let found = (reads && !changed.contains(&p.local))
            .then(|| {
                let mut paths = Paths {
                    cx,
                    param: p,
                    found: BTreeMap::new(),
                };
                let source = paths.rewrite(source.clone())?;
                let new = |p: &Param| mentions_word(&text, &p.name);
                (!paths.found.values().any(new)).then_some((paths.found, source))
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

/// The locals that `stmts` assign, borrow mutably or move, or do so to
/// something they refer to.
fn changed(stmts: &[&llbc::Statement]) -> BTreeSet<usize> {
    fn root(p: &Place) -> Option<usize> {
        match &p.kind {
            PlaceKind::Local(l) => Some(l.index()),
            PlaceKind::Projection(inner) => root(&inner.0),
            PlaceKind::Global(_) => None,
        }
    }
    let mut out = BTreeSet::new();
    for s in stmts {
        s.dyn_visit_in_body(|s: &llbc::Statement| match &s.kind {
            llbc::StatementKind::Assign(p, _) => out.extend(root(p)),
            llbc::StatementKind::Call { dest, .. } => out.extend(root(dest)),
            _ => {}
        });
        s.dyn_visit_in_body(|r: &Rvalue| match r {
            Rvalue::Ref { place, kind, .. }
                if !matches!(kind, BorrowKind::Shared | BorrowKind::Shallow) =>
            {
                out.extend(root(place));
            }
            Rvalue::RawPtr { place, .. } => out.extend(root(place)),
            _ => {}
        });
        s.dyn_visit_in_body(|o: &Operand| {
            if let Operand::Move(p) = o
                && matches!(p.kind, PlaceKind::Projection(_))
            {
                out.extend(root(p));
            }
        });
    }
    out
}

struct Paths<'p, 'c, 'a> {
    cx: &'c Cx<'a>,
    param: &'p Param,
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

    /// The name of the parameter for what `path` leads to, of type `ty`, and
    /// whether it is a reference to that.
    fn take(&mut self, path: Path, ty: Ty) -> (String, bool) {
        let by_value = matches!(ty.kind(), TyKind::Ref(..)) || self.cx.is_copy(&ty);
        let pass = if by_value {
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
