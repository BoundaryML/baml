//! A declaration as the JSON of its class in the `baml.ast` namespace.

use baml_syntax::{
    nodes::{
        AnyClassMember, AnyDoc, AnyEnumMember, AnyExpr, AnyFunctionBody, AnyId, AnyImplMember,
        AnyInterfaceMember, AnyItem, AnyPattern, ArgList, FileTree, FunctionDef, GenericParamList,
        ImplementsBlock, MacroAttribute, Name, Param,
    },
    token::TokenIdx,
    tree::{AnyNodeId, Id, List, Missing, NodeKindOf, NodeUnion},
};
use serde_json::{Value, json};
use text_size::{TextRange, TextSize};

/// A declaration that a macro can go on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Target {
    Item(AnyItem),
    Method(Id<FunctionDef>),
    ImplementsBlock(Id<ImplementsBlock>),
}

/// Why a declaration cannot be given to a macro.
pub(crate) type Unsupported = String;

type Read<T> = Result<T, Unsupported>;

pub(crate) struct Reader<'t> {
    pub(crate) tree: &'t FileTree,
}

impl<'t> Reader<'t> {
    pub(crate) fn new(tree: &'t FileTree) -> Self {
        Self { tree }
    }

    /// The text range of a node, from its first token to its last.
    pub(crate) fn range(&self, node: AnyNodeId) -> TextRange {
        let span = baml_syntax::tree::TreeWalk::span(self.tree.arenas(), node);
        self.tree.tokens().text_range(span)
    }

    fn range_of<T: NodeKindOf>(&self, id: Id<T>) -> TextRange {
        self.range(AnyNodeId::of(id))
    }

    fn token(&self, token: TokenIdx) -> TextRange {
        self.tree.tokens().range(token)
    }

    pub(crate) fn text(&self, range: TextRange) -> &'t str {
        &self.tree.text()[range]
    }

    fn piece(&self, range: TextRange) -> Value {
        json!({
            "text": self.text(range),
            "quoted": false,
            "file": "",
            "hash": "",
            "at": u32::from(range.start()),
        })
    }

    /// An object whose only field is `_pieces`: a name, a type, code.
    fn code(&self, range: TextRange) -> Value {
        json!({ "_pieces": [self.piece(range)] })
    }

    fn docs_of(&self, target: Target) -> Option<List<AnyDoc>> {
        let arenas = self.tree.arenas();
        match target {
            Target::Item(item) => match item {
                AnyItem::Function(id) => Some(arenas.get(id).docs),
                AnyItem::Class(id) => Some(arenas.get(id).docs),
                AnyItem::Enum(id) => Some(arenas.get(id).docs),
                AnyItem::Interface(id) => Some(arenas.get(id).docs),
                AnyItem::ImplementsFor(id) => Some(arenas.get(id).docs),
                AnyItem::TypeAlias(id) => Some(arenas.get(id).docs),
                AnyItem::Let(id) => Some(arenas.get(id).docs),
                AnyItem::Test(id) => Some(arenas.get(id).docs),
                AnyItem::TypeBinding(_) | AnyItem::Removed(_) | AnyItem::Bogus(_) => None,
            },
            Target::Method(id) => Some(arenas.get(id).docs),
            Target::ImplementsBlock(id) => Some(arenas.get(id).docs),
        }
    }

    /// The `#[...]` of a declaration, in order.
    pub(crate) fn macros_of(&self, target: Target) -> Vec<Id<MacroAttribute>> {
        let docs = self.docs_of(target);
        docs.map_or(&[][..], |docs| self.tree.list(docs))
            .iter()
            .filter_map(|doc| match doc {
                AnyDoc::Macro(id) => Some(*id),
                _ => None,
            })
            .collect()
    }

    pub(crate) fn target_range(&self, target: Target) -> TextRange {
        match target {
            Target::Item(item) => self.range(item.node_id()),
            Target::Method(id) => self.range_of(id),
            Target::ImplementsBlock(id) => self.range_of(id),
        }
    }

    /// The name of the class of `baml.ast` that `target` is given to a macro as.
    pub(crate) fn kind(target: Target) -> Read<&'static str> {
        Ok(match target {
            Target::Method(_) => "Function",
            Target::ImplementsBlock(_) => "Implements",
            Target::Item(item) => match item {
                AnyItem::Function(_) => "Function",
                AnyItem::Class(_) => "Class",
                AnyItem::Enum(_) => "Enum",
                AnyItem::Interface(_) => "Interface",
                AnyItem::ImplementsFor(_) => "Implements",
                AnyItem::TypeAlias(_) => "TypeAlias",
                AnyItem::Let(_) => "Let",
                AnyItem::Test(_) => "Test",
                AnyItem::TypeBinding(_) | AnyItem::Removed(_) | AnyItem::Bogus(_) => {
                    return Err("a macro cannot go here".to_string());
                }
            },
        })
    }

    /// The declarations with a `#[...]` that are not in another one with a
    /// `#[...]`, in source order.
    pub(crate) fn annotated(&self) -> Vec<Target> {
        let arenas = self.tree.arenas();
        let mut out = Vec::new();
        for &item in self.tree.list(self.tree.get(self.tree.root()).items) {
            let target = Target::Item(item);
            if !self.macros_of(target).is_empty() {
                out.push(target);
                continue;
            }
            let mut add = |target: Target| {
                if self.macros_of(target).is_empty() {
                    false
                } else {
                    out.push(target);
                    true
                }
            };
            match item {
                AnyItem::Class(id) => {
                    for &member in self.tree.list(arenas.get(id).members) {
                        match member {
                            AnyClassMember::Method(id) => {
                                add(Target::Method(id));
                            }
                            AnyClassMember::Implements(id) => {
                                if !add(Target::ImplementsBlock(id)) {
                                    for &member in self.tree.list(arenas.get(id).members) {
                                        if let AnyImplMember::Method(id) = member {
                                            add(Target::Method(id));
                                        }
                                    }
                                }
                            }
                            AnyClassMember::Field(_) | AnyClassMember::Bogus(_) => {}
                        }
                    }
                }
                AnyItem::ImplementsFor(id) => {
                    for &member in self.tree.list(arenas.get(id).members) {
                        if let AnyImplMember::Method(id) = member {
                            add(Target::Method(id));
                        }
                    }
                }
                AnyItem::Interface(id) => {
                    for &member in self.tree.list(arenas.get(id).members) {
                        if let AnyInterfaceMember::Method(id) = member {
                            add(Target::Method(id));
                        }
                    }
                }
                _ => {}
            }
        }
        out
    }

    /// `target` without `attribute`, which is the macro it is given to.
    pub(crate) fn json(&self, target: Target, attribute: Id<MacroAttribute>) -> Read<Value> {
        let arenas = self.tree.arenas();
        match target {
            Target::Method(id) => self.function(id, Some(attribute)),
            Target::ImplementsBlock(id) => self.implements_block(id, Some(attribute)),
            Target::Item(item) => match item {
                AnyItem::Function(id) => self.function(id, Some(attribute)),
                AnyItem::Class(id) => self.class(id, attribute),
                AnyItem::Enum(id) => self.enumeration(id, attribute),
                AnyItem::Interface(id) => {
                    let node = arenas.get(id);
                    let name = self.range_of(present(node.name)?);
                    Ok(json!({
                        "name": self.code(name),
                        "docs": self.docs(node.docs),
                        "_head": self.head(node.docs, node.kw.idx, name.start(), attribute),
                        "_rest": [self.piece(TextRange::new(name.end(), self.range_of(id).end()))],
                    }))
                }
                AnyItem::ImplementsFor(id) => {
                    let node = arenas.get(id);
                    let interface = self.range(present(node.target)?.node_id());
                    let target = self.range(present(node.self_ty)?.node_id());
                    let first = node.default_kw.map_or(node.kw.idx, |kw| kw.idx);
                    Ok(json!({
                        "interface": self.code(interface),
                        "target": self.code(target),
                        "docs": self.docs(node.docs),
                        "_head": self.head(node.docs, first, interface.start(), attribute),
                        "_rest": [self.piece(TextRange::new(target.end(), self.range_of(id).end()))],
                    }))
                }
                AnyItem::TypeAlias(id) => {
                    let node = arenas.get(id);
                    let name = self.range_of(present(node.name)?);
                    let generics: Vec<Value> = node
                        .generics
                        .iter()
                        .map(|&generics| self.piece(self.range_of(generics)))
                        .collect();
                    Ok(json!({
                        "name": self.code(name),
                        "docs": self.docs(node.docs),
                        "type": self.code(self.range(present(node.ty)?.node_id())),
                        "_head": self.head(node.docs, node.kw.idx, name.start(), attribute),
                        "_generics": generics,
                    }))
                }
                AnyItem::Let(id) => {
                    let node = arenas.get(id);
                    let stmt = arenas.get(node.stmt);
                    let AnyPattern::Binding(pattern) = present(stmt.pattern)? else {
                        return Err("a macro cannot go on a pattern".to_string());
                    };
                    let pattern = arenas.get(pattern);
                    let name = self.range_of(pattern.name);
                    let ty = match pattern.ascription {
                        Some(ascription) => {
                            self.code(self.range(present(ascription.pattern)?.node_id()))
                        }
                        None => Value::Null,
                    };
                    Ok(json!({
                        "name": self.code(name),
                        "docs": self.docs(node.docs),
                        "type": ty,
                        "value": self.expr(present(stmt.init)?),
                        "_head": self.head(node.docs, stmt.introducer.idx, name.start(), attribute),
                    }))
                }
                AnyItem::Test(id) => {
                    let node = arenas.get(id);
                    let name = self.range(present(node.name)?.node_id());
                    let body = present(node.body)?;
                    let with = TextRange::new(name.end(), self.range_of(body).start());
                    Ok(json!({
                        "name": self.code(name),
                        "docs": self.docs(node.docs),
                        "body": self.block(body)?,
                        "_head": self.head(node.docs, node.kw.idx, name.start(), attribute),
                        "_with": [self.piece(with)],
                    }))
                }
                AnyItem::TypeBinding(_) | AnyItem::Removed(_) | AnyItem::Bogus(_) => {
                    Err("a macro cannot go here".to_string())
                }
            },
        }
    }

    // ── Declarations ────────────────────────────────────────────────────────

    fn function(&self, id: Id<FunctionDef>, without: Option<Id<MacroAttribute>>) -> Read<Value> {
        let arenas = self.tree.arenas();
        let node = arenas.get(id);
        if node.macro_kw.is_some() {
            return Err("a macro cannot go on a macro".to_string());
        }
        let body = match node.body {
            Some(Ok(AnyFunctionBody::Expr(body))) if node.modifier.is_none() => body,
            _ => return Err("a macro cannot go on a function that has no BAML body".to_string()),
        };
        let params = present(node.params)?;
        let params = self
            .tree
            .list(arenas.get(params).params)
            .iter()
            .map(|param| self.param(param.item))
            .collect::<Read<Vec<Value>>>()?;
        let throws = match node.throws {
            Some(throws) => self.code(self.range(present(arenas.get(throws).ty)?.node_id())),
            None => Value::Null,
        };
        let returns = present(arenas.get(present(node.ret)?).ty)?;
        Ok(json!({
            "name": self.name(present(node.name)?),
            "docs": self.docs(node.docs),
            "generics": self.generics(node.generics)?,
            "params": params,
            "returns": self.code(self.range(returns.node_id())),
            "throws": throws,
            "body": self.block(body)?,
            "_macros": self.other_lines(node.docs, without, true),
            "_prefix": if node.inline_kw.is_some() { "inline " } else { "" },
        }))
    }

    fn param(&self, id: Id<Param>) -> Read<Value> {
        let arenas = self.tree.arenas();
        let node = arenas.get(id);
        let ty = match node.ascription {
            Some(ascription) => {
                self.code(self.range(present(arenas.get(ascription).ty)?.node_id()))
            }
            None => Value::Null,
        };
        let default = match node.default {
            Some(default) => self.expr(present(arenas.get(default).value)?),
            None => Value::Null,
        };
        Ok(json!({
            "name": self.name(present(node.name)?),
            "type": ty,
            "default": default,
        }))
    }

    fn generics(&self, list: Option<Id<GenericParamList>>) -> Read<Vec<Value>> {
        let arenas = self.tree.arenas();
        let Some(list) = list else {
            return Ok(vec![]);
        };
        self.tree
            .list(arenas.get(list).params)
            .iter()
            .map(|param| {
                let param = arenas.get(param.item);
                let mut bounds = Vec::new();
                if let Some(id) = param.bounds {
                    let types = std::iter::once(arenas.get(id).first)
                        .chain(self.tree.list(arenas.get(id).rest).iter().map(|arm| arm.ty));
                    for ty in types {
                        bounds.push(self.code(self.range(present(ty)?.node_id())));
                    }
                }
                Ok(json!({ "name": self.name(param.name), "bounds": bounds }))
            })
            .collect()
    }

    fn class(
        &self,
        id: Id<baml_syntax::nodes::ClassDef>,
        attribute: Id<MacroAttribute>,
    ) -> Read<Value> {
        let arenas = self.tree.arenas();
        let node = arenas.get(id);
        if node.rust.is_some() {
            return Err("a macro cannot go on a `rust` class".to_string());
        }
        let mut fields = Vec::new();
        let mut methods = Vec::new();
        let mut implements = Vec::new();
        for &member in self.tree.list(node.members) {
            match member {
                AnyClassMember::Field(id) => {
                    let field = arenas.get(id);
                    fields.push(json!({
                        "name": self.name(field.name),
                        "type": self.code(self.range(present(field.ty)?.node_id())),
                        "docs": self.docs(field.docs),
                        "tags": self.tags(field.docs)?,
                        "_macros": self.other_lines(field.docs, None, false),
                    }));
                }
                AnyClassMember::Method(id) => methods.push(self.function(id, None)?),
                AnyClassMember::Implements(id) => {
                    implements.push(self.implements_block(id, None)?);
                }
                AnyClassMember::Bogus(_) => return Err(syntax_error()),
            }
        }
        Ok(json!({
            "name": self.name(present(node.name)?),
            "docs": self.docs(node.docs),
            "generics": self.generics(node.generics)?,
            "fields": fields,
            "methods": methods,
            "implements": implements,
            "tags": self.tags(node.docs)?,
            "_macros": self.other_lines(node.docs, Some(attribute), false),
        }))
    }

    fn enumeration(
        &self,
        id: Id<baml_syntax::nodes::EnumDef>,
        attribute: Id<MacroAttribute>,
    ) -> Read<Value> {
        let arenas = self.tree.arenas();
        let node = arenas.get(id);
        let mut variants = Vec::new();
        for &member in self.tree.list(node.members) {
            let AnyEnumMember::Variant(id) = member else {
                return Err(syntax_error());
            };
            let variant = arenas.get(id);
            variants.push(json!({
                "name": self.name(variant.name),
                "docs": self.docs(variant.docs),
                "tags": self.tags(variant.docs)?,
                "_macros": self.other_lines(variant.docs, None, false),
            }));
        }
        Ok(json!({
            "name": self.name(present(node.name)?),
            "docs": self.docs(node.docs),
            "variants": variants,
            "tags": self.tags(node.docs)?,
            "_macros": self.other_lines(node.docs, Some(attribute), false),
        }))
    }

    fn implements_block(
        &self,
        id: Id<ImplementsBlock>,
        without: Option<Id<MacroAttribute>>,
    ) -> Read<Value> {
        let node = self.tree.get(id);
        let interface = self.range(present(node.target)?.node_id());
        let mut head = self.other_lines(node.docs, without, true);
        head.push(self.piece(TextRange::new(
            self.token(node.kw.idx).start(),
            interface.start(),
        )));
        Ok(json!({
            "interface": self.code(interface),
            "target": Value::Null,
            "docs": self.docs(node.docs),
            "_head": head,
            "_rest": [self.piece(TextRange::new(interface.end(), self.range_of(id).end()))],
        }))
    }

    // ── Parts ───────────────────────────────────────────────────────────────

    /// Everything before the name of a declaration but its docs and `attribute`.
    fn head(
        &self,
        docs: List<AnyDoc>,
        first: TokenIdx,
        name: TextSize,
        attribute: Id<MacroAttribute>,
    ) -> Vec<Value> {
        let mut head = self.other_lines(docs, Some(attribute), true);
        head.push(self.piece(TextRange::new(self.token(first).start(), name)));
        head
    }

    fn name(&self, id: Id<Name>) -> Value {
        self.code(self.range_of(id))
    }

    fn expr(&self, expr: AnyExpr) -> Value {
        self.code(self.range(expr.node_id()))
    }

    /// The code between the braces of `id`.
    fn block(&self, id: Id<baml_syntax::nodes::Block>) -> Read<Value> {
        let node = self.tree.get(id);
        let r = present(node.r)?;
        Ok(self.code(TextRange::new(
            self.token(node.l.idx).end(),
            self.token(r.idx).start(),
        )))
    }

    /// The `///` lines without their slashes, or null.
    fn docs(&self, docs: List<AnyDoc>) -> Value {
        let lines: Vec<&str> = self
            .tree
            .list(docs)
            .iter()
            .filter_map(|doc| match doc {
                AnyDoc::Doc(id) => {
                    let line = self.text(self.range_of(*id)).trim_end();
                    let line = line.trim_start_matches('/');
                    Some(line.strip_prefix(' ').unwrap_or(line))
                }
                _ => None,
            })
            .collect();
        if lines.is_empty() {
            Value::Null
        } else {
            Value::String(lines.join("\n"))
        }
    }

    /// The macros but `without`, the `//baml:` lines and, with `tags`, the tags
    /// among `docs`, each followed by a line break.
    fn other_lines(
        &self,
        docs: List<AnyDoc>,
        without: Option<Id<MacroAttribute>>,
        tags: bool,
    ) -> Vec<Value> {
        let mut out = Vec::new();
        for doc in self.tree.list(docs) {
            let range = match *doc {
                AnyDoc::Macro(id) if Some(id) != without => self.range_of(id),
                AnyDoc::Attribute(id) if tags => self.range_of(id),
                AnyDoc::Directive(id) => self.range_of(id),
                _ => continue,
            };
            let line_break =
                json!({ "text": "\n", "quoted": false, "file": "", "hash": "", "at": -1 });
            out.push(line_break.clone());
            out.push(self.piece(range));
            out.push(line_break);
        }
        out
    }

    fn tags(&self, docs: List<AnyDoc>) -> Read<Vec<Value>> {
        let arenas = self.tree.arenas();
        let mut tags = Vec::new();
        for doc in self.tree.list(docs) {
            let AnyDoc::Attribute(id) = *doc else {
                continue;
            };
            let args = match arenas.get(id).args {
                Some(args) => self.args(args)?,
                None => vec![],
            };
            tags.push(json!({
                "name": self.code(self.range_of(present(arenas.get(id).path)?)),
                "args": args,
            }));
        }
        Ok(tags)
    }

    fn args(&self, args: Id<ArgList>) -> Read<Vec<Value>> {
        let arenas = self.tree.arenas();
        self.tree
            .list(arenas.get(args).args)
            .iter()
            .map(|arg| {
                let arg = arenas.get(arg.item);
                Ok(json!({
                    "name": arg.label.map_or(Value::Null, |label| self.name(label.name)),
                    "value": self.expr(present(arg.value)?),
                }))
            })
            .collect()
    }
}

/// `node` and every node under it.
pub(crate) fn nodes_under(tree: &FileTree, node: AnyNodeId) -> Vec<AnyId> {
    nodes_where(tree, node, |_| true)
}

/// `node` and the nodes under it, without those under a node that `enter` says
/// no to.
pub(crate) fn nodes_where(
    tree: &FileTree,
    node: AnyNodeId,
    enter: impl Fn(AnyId) -> bool,
) -> Vec<AnyId> {
    struct Children(Vec<AnyNodeId>);
    impl baml_syntax::tree::Visitor for Children {
        fn node(&mut self, _field: &'static str, id: AnyNodeId) {
            self.0.push(id);
        }
        fn token(&mut self, _field: &'static str, _token: TokenIdx) {}
        fn range(&mut self, _field: &'static str, _range: baml_syntax::tree::TokenRange) {}
        fn missing(&mut self, _field: &'static str, _missing: Missing) {}
    }
    let mut pending = Children(vec![node]);
    let mut out = Vec::new();
    while let Some(id) = pending.0.pop() {
        let typed = id.typed();
        out.push(typed);
        if enter(typed) {
            baml_syntax::tree::TreeWalk::walk_node(tree.arenas(), id, &mut pending);
        }
    }
    out
}

fn present<T>(part: Result<T, Missing>) -> Read<T> {
    part.map_err(|_| syntax_error())
}

fn syntax_error() -> Unsupported {
    "a macro cannot go on code with a syntax error".to_string()
}
