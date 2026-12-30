//! Attributes: `@name(args)` on a line of its own before a declaration, the
//! arguments all on one line, within the width rustfmt gives an
//! attribute's, or one per line with a trailing comma.

use baml_syntax::{
    nodes::{ArgList, Attribute, DottedName, MacroAttribute},
    tree::{AnyNodeId, Id},
};

use crate::{
    format::{FormatNode, Formatter},
    ir::Doc,
};

/// Format an attribute's `(args)` list using the attribute-width heuristic and
/// normal call-argument (`Arg`) formatting.
fn format_attr_args<'a>(f: &Formatter<'a>, id: Id<ArgList>) -> Doc<'a> {
    let node = f.tree.get(id);
    let doc = f.delimited(
        node.l,
        f.tree.list(node.args),
        f.tree.present(node.r),
        Some(f.heuristics.attr_args),
        AnyNodeId::of,
        |arg| f.node(arg),
    );
    f.with_comments(id, doc)
}

/// `@name(args)`
impl FormatNode for Attribute {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        f.docs.concat([
            f.token(node.at),
            f.node(f.tree.present(node.path)),
            node.args.map_or(Doc::NIL, |args| format_attr_args(f, args)),
        ])
    }
}

/// `#[name(args)]`
impl FormatNode for MacroAttribute {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        f.docs.concat([
            f.token(node.hash),
            f.token(node.l),
            f.node(f.tree.present(node.path)),
            node.args.map_or(Doc::NIL, |args| format_attr_args(f, args)),
            f.token(f.tree.present(node.r)),
        ])
    }
}

/// `a.b.c`
impl FormatNode for DottedName {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        let d = f.docs;
        d.concat(std::iter::once(f.node(node.head)).chain(
            f.tree.list(node.segments).iter().map(|segment| {
                d.concat([f.token(segment.dot), f.node(f.tree.present(segment.name))])
            }),
        ))
    }
}
