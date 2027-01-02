use baml_syntax::{
    Token,
    nodes::{
        AnyDoc, AnyFunctionBody, AnyType, AssocTypeDecl, AssocTypeDef, ClassDef, DefaultValue,
        Directive, DocLine, EnumDef, EnumVariant, Field, FunctionDef, GenericParamList, GlobalDef,
        ImplementsBlock, ImplementsFor, InterfaceDef, InterfaceFieldLink, LendsClause, LendsEntry,
        LetItem, MethodSig, Name, Param, ParamList, RequiresClause, ReturnType, StringLit, TestDef,
        ThrowsClause, TypeAliasDef, TypeAscription, WithClause,
    },
    token::{Token, TokenIdx, TokenSet},
    tree::{AnyNodeId, Id, List, NodeUnion},
};

use crate::{
    format::{FormatNode, Formatter, layout::ListItem},
    ir::{Doc, GroupId},
};

impl FormatNode for Name {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        f.token(f.tree.get(id).token)
    }
}

/// A `///`, `//baml:` or `//#` line, without the trailing blanks it was
/// written with (an editor continuing a doc comment leaves `/// `).
pub(super) fn comment_line<'a, S: TokenSet>(f: &Formatter<'a>, token: Token<S>) -> Doc<'a> {
    f.spelled(f.tree.token_text(token.idx).trim_end(), token.idx)
}

impl FormatNode for DocLine {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        comment_line(f, f.tree.get(id).token)
    }
}

impl FormatNode for Directive {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        comment_line(f, f.tree.get(id).token)
    }
}

struct Signature {
    docs: List<AnyDoc>,
    macro_kw: Option<Token!["macro"]>,
    inline_kw: Option<Token!["inline"]>,
    modifier: Option<Token![FunctionModifier]>,
    rust_crate: Option<Id<StringLit>>,
    kw: Token!["function"],
    name: Id<Name>,
    generics: Option<Id<GenericParamList>>,
    params: Id<ParamList>,
    ret: Id<ReturnType>,
    lends: Option<Id<LendsClause>>,
    throws: Option<Id<ThrowsClause>>,
}

impl Signature {
    fn doc<'a>(&self, f: &Formatter<'a>) -> Doc<'a> {
        let d = f.docs;
        let ret = AnyNodeId::of(self.ret);
        let params = AnyNodeId::of(self.params);
        let (rest, _) = signature(
            f,
            d.concat([f.leading_of(params), f.bare(params)]),
            f.trailing_of(params),
            d.concat([f.leading_of(ret), f.bare(ret)]),
            f.trailing_of(ret),
            self.lends,
            self.throws,
        );
        let head = self
            .macro_kw
            .map(|kw| kw.idx)
            .or_else(|| self.inline_kw.map(|kw| kw.idx))
            .or_else(|| self.modifier.map(|modifier| modifier.idx))
            .unwrap_or(self.kw.idx);
        d.concat([
            f.docs(self.docs, head),
            self.macro_kw
                .map_or(Doc::NIL, |kw| d.concat([f.token(kw), Doc::SPACE])),
            self.inline_kw
                .map_or(Doc::NIL, |kw| d.concat([f.token(kw), Doc::SPACE])),
            self.modifier.map_or(Doc::NIL, |modifier| {
                d.concat([
                    f.token(modifier),
                    Doc::SPACE,
                    self.rust_crate.map_or(Doc::NIL, |crate_name| {
                        d.concat([f.node(crate_name), Doc::SPACE])
                    }),
                ])
            }),
            f.token(self.kw),
            Doc::SPACE,
            f.node(self.name),
            self.generics.map_or(Doc::NIL, |generics| f.node(generics)),
            rest,
        ])
    }
}

pub(super) fn signature<'a>(
    f: &Formatter<'a>,
    params: Doc<'a>,
    params_trailing: Doc<'a>,
    ret: Doc<'a>,
    ret_trailing: Doc<'a>,
    lends: Option<Id<LendsClause>>,
    throws: Option<Id<ThrowsClause>>,
) -> (Doc<'a>, GroupId<'a>) {
    let d = f.docs;
    let lends = match lends {
        None => Doc::NIL,
        Some(lends) => {
            let id = AnyNodeId::of(lends);
            d.concat([
                d.group(d.indent(d.concat([
                    Doc::SOFT_LINE_OR_SPACE,
                    f.leading_of(id),
                    f.bare(id),
                ]))),
                f.trailing_of(id),
            ])
        }
    };
    let throws = match throws {
        None => Doc::NIL,
        Some(throws) => {
            let id = AnyNodeId::of(throws);
            d.concat([
                d.group(d.indent(d.concat([
                    Doc::SOFT_LINE_OR_SPACE,
                    f.leading_of(id),
                    f.bare(id),
                ]))),
                f.trailing_of(id),
            ])
        }
    };
    let ret = d.concat([Doc::SPACE, ret]);
    let doc = if params_trailing.will_break() {
        d.concat([
            d.group(params),
            params_trailing,
            d.indent(d.concat([ret, ret_trailing, lends, throws])),
        ])
    } else if ret.will_break() {
        // A comment inside the return type ends a line: grouped with it,
        // the parameters would break for nothing.
        d.concat([
            d.group(d.concat([params, params_trailing])),
            ret,
            ret_trailing,
            lends,
            throws,
        ])
    } else {
        d.concat([
            d.group(d.concat([params, params_trailing, ret])),
            ret_trailing,
            lends,
            throws,
        ])
    };
    d.group_with_id(doc)
}

impl FormatNode for FunctionDef {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        let signature = Signature {
            docs: node.docs,
            macro_kw: node.macro_kw,
            inline_kw: node.inline_kw,
            modifier: node.modifier,
            rust_crate: node.rust_crate,
            kw: node.kw,
            name: f.tree.present(node.name),
            generics: node.generics,
            params: f.tree.present(node.params),
            ret: f.tree.present(node.ret),
            lends: node.lends,
            throws: node.throws,
        };
        let Some(body) = node.body else {
            return signature.doc(f);
        };
        let body = match f.tree.present(body) {
            AnyFunctionBody::Expr(block) => f.expanded_block(block),
            AnyFunctionBody::Bogus(bogus) => f.tree.absent(bogus),
        };
        f.docs.concat([signature.doc(f), Doc::HANG_LINE, body])
    }
}

impl FormatNode for MethodSig {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        let signature = Signature {
            docs: node.docs,
            macro_kw: None,
            inline_kw: node.inline_kw,
            modifier: None,
            rust_crate: None,
            kw: node.kw,
            name: f.tree.present(node.name),
            generics: node.generics,
            params: f.tree.present(node.params),
            ret: f.tree.present(node.ret),
            lends: node.lends,
            throws: node.throws,
        };
        f.docs
            .concat([signature.doc(f), f.separator(node.semi, ";")])
    }
}

impl FormatNode for ReturnType {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        f.docs.concat([
            f.spelled("->", node.arrow.idx),
            f.after_operator([node.arrow.idx], f.tree.present(node.ty)),
        ])
    }
}

impl FormatNode for LendsClause {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        let d = f.docs;
        let items: Vec<ListItem<'a>> = f
            .tree
            .list(node.entries)
            .iter()
            .enumerate()
            .map(|(i, entry)| {
                f.list_item(
                    AnyNodeId::of(entry.item),
                    entry.sep.map(|comma| comma.idx),
                    i == 0,
                )
            })
            .collect();
        d.concat([
            f.token(node.kw),
            node.mut_kw
                .map_or(Doc::NIL, |mut_kw| d.concat([Doc::SPACE, f.token(mut_kw)])),
            Doc::SPACE,
            d.group(f.list_parts(
                AnyNodeId::of(id),
                f.tree.present(node.l).idx,
                &items,
                f.tree.present(node.r).idx,
                true,
                f.heuristics.object_fields,
            )),
        ])
    }
}

impl FormatNode for LendsEntry {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        f.docs.concat([
            node.mut_kw.map_or(Doc::NIL, |mut_kw| {
                f.docs.concat([f.token(mut_kw), Doc::SPACE])
            }),
            f.node(node.path),
        ])
    }
}

impl FormatNode for ThrowsClause {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        f.docs.concat([
            f.token(node.kw),
            f.after_operator([node.kw.idx], f.tree.present(node.ty)),
        ])
    }
}

/// `(a: A, b: B)` without a group of its own: the signature or lambda
/// around it groups it with what follows, so that the parameters break
/// before the return type.
impl FormatNode for ParamList {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        f.delimited_parts(
            node.l,
            f.tree.list(node.params),
            f.tree.present(node.r),
            None,
            AnyNodeId::of,
            |param| f.node(param),
        )
    }
}

impl FormatNode for Param {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        let name = node.name;
        let before_default = node.ascription.map_or(AnyNodeId::of(name), AnyNodeId::of);
        let default = node.default.map_or(Doc::NIL, |default| {
            f.continuation(before_default, f.node(default))
        });
        f.docs.concat([
            node.modifier
                .map_or(Doc::NIL, |m| f.docs.concat([f.token(m), Doc::SPACE])),
            f.node(name),
            f.continuation(
                AnyNodeId::of(name),
                f.docs.concat([
                    node.ascription
                        .map_or(Doc::NIL, |ascription| f.node(ascription)),
                    default,
                ]),
            ),
        ])
    }
}

impl FormatNode for TypeAscription {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        let colon = f.tree.present(node.colon);
        f.docs.concat([
            f.token(colon),
            f.after_operator([colon.idx], f.tree.present(node.ty)),
        ])
    }
}

impl FormatNode for DefaultValue {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        f.docs.concat([
            Doc::SPACE,
            f.token(node.eq),
            f.assigned([node.eq.idx], f.tree.present(node.value)),
        ])
    }
}

impl FormatNode for ClassDef {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        let head = node.rust.map_or(node.kw.idx, |rust| rust.idx);
        f.docs.concat([
            f.docs(node.docs, head),
            node.rust.map_or(Doc::NIL, |rust| {
                f.docs.concat([
                    f.token(rust),
                    Doc::SPACE,
                    node.rust_crate.map_or(Doc::NIL, |crate_name| {
                        f.docs.concat([f.node(crate_name), Doc::SPACE])
                    }),
                ])
            }),
            f.token(node.kw),
            Doc::SPACE,
            f.node(f.tree.present(node.name)),
            node.generics.map_or(Doc::NIL, |generics| f.node(generics)),
            Doc::SPACE,
            f.body(
                AnyNodeId::of(id),
                f.tree.present(node.l),
                f.tree.list(node.members),
                f.tree.present(node.r),
            ),
        ])
    }
}

impl FormatNode for Field {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        let d = f.docs;
        let first = node
            .mut_kw
            .map_or_else(|| f.tree.get(node.name).token.idx, |mut_kw| mut_kw.idx);
        let colon = f.tree.present(node.colon);
        d.concat([
            f.docs(node.docs, first),
            d.group(
                d.concat([
                    node.mut_kw
                        .map_or(Doc::NIL, |mut_kw| d.concat([f.token(mut_kw), Doc::SPACE])),
                    f.node(node.name),
                    f.continuation(
                        AnyNodeId::of(node.name),
                        d.concat([
                            f.token(colon),
                            f.after_operator([colon.idx], f.tree.present(node.ty)),
                        ]),
                    ),
                ]),
            ),
            f.separator(node.sep, ","),
        ])
    }
}

impl FormatNode for EnumDef {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        f.docs.concat([
            f.docs(node.docs, node.kw.idx),
            f.token(node.kw),
            Doc::SPACE,
            f.node(f.tree.present(node.name)),
            Doc::SPACE,
            f.body(
                AnyNodeId::of(id),
                f.tree.present(node.l),
                f.tree.list(node.members),
                f.tree.present(node.r),
            ),
        ])
    }
}

impl FormatNode for EnumVariant {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        let d = f.docs;
        let name = f.tree.get(node.name).token.idx;
        d.concat([
            f.docs(node.docs, name),
            f.node(node.name),
            f.separator(node.sep, ","),
        ])
    }
}

impl FormatNode for InterfaceDef {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        let d = f.docs;
        let name = f.tree.present(node.name);
        let before = node.generics.map_or(AnyNodeId::of(name), AnyNodeId::of);
        let requires = match node.requires {
            Some(requires) => {
                f.continuation(before, d.concat([Doc::SPACE, requires_clause(f, requires)]))
            }
            None => Doc::NIL,
        };
        d.concat([
            f.docs(node.docs, node.kw.idx),
            f.token(node.kw),
            Doc::SPACE,
            f.node(name),
            node.generics.map_or(Doc::NIL, |generics| f.node(generics)),
            requires,
            Doc::HANG_LINE,
            f.body(
                AnyNodeId::of(id),
                f.tree.present(node.l),
                f.tree.list(node.members),
                f.tree.present(node.r),
            ),
        ])
    }
}

fn requires_clause<'a>(f: &Formatter<'a>, id: Id<RequiresClause>) -> Doc<'a> {
    let node = f.tree.get(id);
    let types = f.tree.present(node.types);
    let any = AnyNodeId::of(id);
    let (items, _) = f.separated(f.tree.list(types.as_list()), f.trailing_of(any), |ty| {
        f.alt(ty)
    });
    f.docs.concat([f.leading_of(any), f.token(node.kw), items])
}

impl FormatNode for RequiresClause {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        requires_clause(f, id)
    }
}

impl FormatNode for AssocTypeDecl {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        let d = f.docs;
        let joints: Vec<(TokenIdx, AnyType)> = node
            .bound
            .map(|bound| (bound.kw.idx, f.tree.present(bound.ty)))
            .into_iter()
            .chain(
                node.default
                    .map(|default| (default.eq.idx, f.tree.present(default.ty))),
            )
            .collect();
        let commented = joints
            .iter()
            .any(|&(kw, ty)| f.comments_between([kw], ty.node_id()));
        let joint = |&(kw, ty): &(TokenIdx, AnyType)| {
            let line = if commented {
                Doc::SPACE
            } else {
                Doc::SOFT_LINE_OR_SPACE
            };
            d.concat([line, f.token_at(kw), f.after_operator([kw], ty)])
        };
        let clauses = d.concat(joints.iter().map(joint));
        let clauses = if commented {
            clauses
        } else {
            d.group(d.indent(clauses))
        };
        d.concat([
            f.docs(node.docs, node.kw.idx),
            f.token(node.kw),
            Doc::SPACE,
            f.node(f.tree.present(node.name)),
            clauses,
            f.separator(node.sep, ";"),
        ])
    }
}

impl FormatNode for AssocTypeDef {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        let name = f.tree.present(node.name);
        let eq = f.tree.present(node.eq);
        f.docs.concat([
            f.docs(node.docs, node.kw.idx),
            f.token(node.kw),
            Doc::SPACE,
            f.node(name),
            f.continuation(
                AnyNodeId::of(name),
                f.docs.concat([
                    Doc::SPACE,
                    f.token(eq),
                    f.after_operator([eq.idx], f.tree.present(node.ty)),
                ]),
            ),
            f.separator(node.sep, ";"),
        ])
    }
}

impl FormatNode for ImplementsBlock {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        let d = f.docs;
        d.concat([
            f.docs(node.docs, node.kw.idx),
            f.spelled("implements", node.kw.idx),
            Doc::SPACE,
            f.alt(f.tree.present(node.target)),
            Doc::SPACE,
            f.body(
                AnyNodeId::of(id),
                f.tree.present(node.l),
                f.tree.list(node.members),
                f.tree.present(node.r),
            ),
        ])
    }
}

impl FormatNode for ImplementsFor {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        let d = f.docs;
        let target = f.tree.present(node.target).node_id();
        // The target's trailing comments are inside the group, so that a
        // line comment there breaks it; the implemented-for type's go after
        // it, so that a line comment there ends the header's line without
        // moving `for` under the target.
        let self_ty = f.tree.present(node.self_ty).node_id();
        let for_clause = d.group(d.concat([
            f.trailing_of(target),
            d.indent(d.concat([
                Doc::SOFT_LINE_OR_SPACE,
                f.token(f.tree.present(node.for_kw)),
                Doc::SPACE,
                f.leading_of(self_ty),
                f.bare(self_ty),
            ])),
        ]));
        let for_clause = d.concat([for_clause, f.trailing_of(self_ty)]);
        let first = node.default_kw.map_or(node.kw.idx, |kw| kw.idx);
        let default_prefix = node
            .default_kw
            .map_or(Doc::NIL, |kw| d.concat([f.token(kw), Doc::SPACE]));
        let kw_doc = if node.default_kw.is_some() {
            f.spelled("implements", node.kw.idx)
        } else {
            f.spelled("implement", node.kw.idx)
        };
        d.concat([
            f.docs(node.docs, first),
            default_prefix,
            kw_doc,
            node.generics.map_or(Doc::NIL, |generics| f.node(generics)),
            Doc::SPACE,
            f.leading_of(target),
            f.bare(target),
            for_clause,
            Doc::HANG_LINE,
            f.body(
                AnyNodeId::of(id),
                f.tree.present(node.l),
                f.tree.list(node.members),
                f.tree.present(node.r),
            ),
        ])
    }
}

impl FormatNode for InterfaceFieldLink {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        let first = f.tree.get(node.iface_field).token.idx;
        f.docs.concat([
            f.docs(node.docs, first),
            f.node(node.iface_field),
            f.continuation(
                AnyNodeId::of(node.iface_field),
                f.docs.concat([
                    Doc::SPACE,
                    f.token(f.tree.present(node.as_kw)),
                    Doc::SPACE,
                    f.node(f.tree.present(node.class_field)),
                ]),
            ),
            f.separator(node.sep, ","),
        ])
    }
}

impl FormatNode for TypeAliasDef {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        let name = f.tree.present(node.name);
        let eq = f.tree.present(node.eq);
        let after_head = node
            .generics
            .map_or_else(|| AnyNodeId::of(name), AnyNodeId::of);
        f.docs.concat([
            f.docs(node.docs, node.kw.idx),
            f.token(node.kw),
            Doc::SPACE,
            f.node(name),
            node.generics.map_or(Doc::NIL, |generics| f.node(generics)),
            f.continuation(
                after_head,
                f.docs.concat([
                    Doc::SPACE,
                    f.token(eq),
                    f.after_operator([eq.idx], f.tree.present(node.ty)),
                ]),
            ),
            f.separator(node.semi, ";"),
        ])
    }
}

impl FormatNode for TestDef {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        let d = f.docs;
        let name = f.tree.present(node.name);
        let with = match node.with {
            Some(with) => {
                let (clause, _) = with_clause(f, with);
                f.continuation(name.node_id(), d.concat([Doc::SPACE, clause]))
            }
            None => Doc::NIL,
        };
        d.concat([
            f.docs(node.docs, node.kw.idx),
            f.token(node.kw),
            Doc::SPACE,
            f.alt(name),
            with,
            Doc::HANG_LINE,
            f.expanded_block(f.tree.present(node.body)),
        ])
    }
}

/// `with a, b` with its comments and the group of its items (see
/// [`Formatter::separated`]), which a `spawn` reads to break its body once
/// the items broke.
pub(super) fn with_clause<'a>(f: &Formatter<'a>, id: Id<WithClause>) -> (Doc<'a>, GroupId<'a>) {
    let node = f.tree.get(id);
    let any = AnyNodeId::of(id);
    let (items, group) = f.separated(f.tree.list(node.items), f.trailing_of(any), |item| {
        f.alt(item)
    });
    (
        f.docs.concat([f.leading_of(any), f.token(node.kw), items]),
        group,
    )
}

impl FormatNode for WithClause {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        with_clause(f, id).0
    }
}

impl FormatNode for GlobalDef {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        let d = f.docs;
        let name = f.tree.present(node.name);
        let eq = f.tree.present(node.eq);
        let after_head = node
            .ascription
            .map_or_else(|| AnyNodeId::of(name), AnyNodeId::of);
        d.concat([
            f.docs(node.docs, node.kw.idx),
            f.token(node.kw),
            Doc::SPACE,
            f.node(name),
            node.ascription
                .map_or(Doc::NIL, |ascription| f.node(ascription)),
            f.continuation(
                after_head,
                d.concat([
                    Doc::SPACE,
                    f.token(eq),
                    f.assigned([eq.idx], f.tree.present(node.init)),
                ]),
            ),
            f.separator(node.semi, ";"),
        ])
    }
}

impl FormatNode for LetItem {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        let first = f.tree.span(node.stmt).start();
        f.docs.concat([f.docs(node.docs, first), f.node(node.stmt)])
    }
}
