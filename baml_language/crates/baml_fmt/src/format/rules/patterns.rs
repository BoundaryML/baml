use baml_syntax::{
    nodes::{
        AnyArrayPatternElement, ArrayPattern, BindingPattern, DestructurePattern, FieldPattern,
        ParenPattern, PatternAscription, RestPattern, TuplePattern, TypePattern, UnionPattern,
        WildcardPattern,
    },
    tree::{AnyNodeId, Id, NodeUnion as _},
};

use super::stmts::binding_introducer;
use crate::{
    format::{FormatNode, Formatter, layout::ListItem},
    ir::Doc,
};

fn ascription<'a>(f: &Formatter<'a>, ascription: Option<PatternAscription>) -> Doc<'a> {
    ascription.map_or(Doc::NIL, |ascription| {
        f.docs.concat([
            f.token(ascription.colon),
            f.after_operator([ascription.colon.idx], f.tree.present(ascription.pattern)),
        ])
    })
}

impl FormatNode for BindingPattern {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        f.docs.concat([
            node.introducer.map_or(Doc::NIL, |intro| {
                f.docs.concat([binding_introducer(f, intro), Doc::SPACE])
            }),
            node.mut_kw.map_or(Doc::NIL, |mut_kw| {
                f.docs.concat([f.token(mut_kw), Doc::SPACE])
            }),
            f.node(node.name),
            ascription(f, node.ascription),
        ])
    }
}

impl FormatNode for WildcardPattern {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        f.docs.concat([
            node.introducer.map_or(Doc::NIL, |intro| {
                f.docs.concat([binding_introducer(f, intro), Doc::SPACE])
            }),
            f.token(node.underscore),
            ascription(f, node.ascription),
        ])
    }
}

impl FormatNode for DestructurePattern {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        let d = f.docs;
        let items: Vec<ListItem<'a>> = f
            .tree
            .list(node.fields)
            .iter()
            .enumerate()
            .map(|(i, field)| {
                f.list_item(
                    AnyNodeId::of(field.item),
                    field.sep.map(|comma| comma.idx),
                    i == 0,
                )
            })
            .collect();
        d.concat([
            node.introducer.map_or(Doc::NIL, |intro| {
                d.concat([binding_introducer(f, intro), Doc::SPACE])
            }),
            f.node(node.path),
            Doc::SPACE,
            d.group(f.list_parts(
                AnyNodeId::of(id),
                node.l.idx,
                &items,
                f.tree.present(node.r).idx,
                true,
                f.heuristics.object_fields,
            )),
        ])
    }
}

impl FormatNode for FieldPattern {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        f.docs.concat([
            node.mut_kw.map_or(Doc::NIL, |mut_kw| {
                f.docs.concat([f.token(mut_kw), Doc::SPACE])
            }),
            f.node(node.name),
            ascription(f, node.sub),
        ])
    }
}

impl FormatNode for ArrayPattern {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        let d = f.docs;
        let items: Vec<ListItem<'a>> = f
            .tree
            .list(node.elements)
            .iter()
            .enumerate()
            .map(|(i, element)| {
                let id = match element.item {
                    AnyArrayPatternElement::Pattern(pattern) => pattern.node_id(),
                    AnyArrayPatternElement::Rest(rest) => AnyNodeId::of(rest),
                    AnyArrayPatternElement::Bogus(bogus) => f.tree.absent(bogus),
                };
                f.list_item(id, element.sep.map(|comma| comma.idx), i == 0)
            })
            .collect();
        d.concat([
            node.introducer.map_or(Doc::NIL, |intro| {
                d.concat([binding_introducer(f, intro), Doc::SPACE])
            }),
            d.group(f.list_parts(
                AnyNodeId::of(id),
                node.l.idx,
                &items,
                f.tree.present(node.r).idx,
                false,
                f.heuristics.array_elements,
            )),
            node.ascription
                .map_or(Doc::NIL, |ascription| f.node(ascription)),
        ])
    }
}

impl FormatNode for RestPattern {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        f.docs.concat([
            f.token(node.dots),
            node.pattern.map_or(Doc::NIL, |pattern| f.alt(pattern)),
        ])
    }
}

impl FormatNode for TypePattern {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        f.alt(f.tree.get(id).ty)
    }
}

impl FormatNode for ParenPattern {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        let d = f.docs;
        d.group(d.concat([
            Doc::LINE_SUFFIX_BOUNDARY,
            d.text("("),
            f.comments_inside(node.l.idx),
            d.indent(d.concat([
                f.line_after_opener(node.l.idx),
                f.alt(f.tree.present(node.inner)),
            ])),
            Doc::SOFT_LINE,
            f.token(f.tree.present(node.r)),
        ]))
    }
}

impl FormatNode for TuplePattern {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        f.docs.concat([
            node.introducer.map_or(Doc::NIL, |intro| {
                f.docs.concat([binding_introducer(f, intro), Doc::SPACE])
            }),
            f.tuple(
                node.l,
                f.tree.list(node.elements),
                f.tree.present(node.r),
                |element| element.node_id(),
                |element| f.alt(element),
            ),
        ])
    }
}

pub(super) fn union_pattern<'a>(f: &Formatter<'a>, id: Id<UnionPattern>, indent: bool) -> Doc<'a> {
    let node = f.tree.get(id);
    let d = f.docs;
    let arms = d.concat(f.tree.list(node.arms.as_list()).iter().map(|arm| {
        d.concat([
            Doc::SOFT_LINE_OR_SPACE,
            f.token(arm.pipe),
            Doc::SPACE,
            f.alt(f.tree.present(arm.pattern)),
        ])
    }));
    let arms = if indent { d.indent(arms) } else { arms };
    d.group(d.concat([f.alt(node.first), arms]))
}

impl FormatNode for UnionPattern {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        union_pattern(f, id, true)
    }
}
