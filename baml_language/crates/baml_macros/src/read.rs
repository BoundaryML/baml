//! A declaration as the JSON of its class in the `ast` package.

use baml_syntax::{
    nodes::{
        AnyClassMember, AnyDoc, AnyEnumMember, AnyExpr, AnyFunctionBody, AnyId, AnyImplMember,
        AnyInterfaceMember, AnyPattern, AnyType, AssocTypeDecl, AssocTypeDef, ClassDef,
        DefaultValue, EnumDef, Field, FileTree, FunctionDef, GenericParamList, ImplementsBlock,
        ImplementsFor, InterfaceDef, LendsClause, MacroAttribute, MethodSig, Name, ParamList,
        ReturnType, ThrowsClause,
    },
    token::TokenIdx,
    tree::{AnyNodeId, Id, List, Missing, NodeKindOf, NodeUnion, TokenRange, TreeWalk, Visitor},
};
use serde_json::{Value, json};
use text_size::TextRange;

/// Why a declaration cannot be given to a macro.
type Unsupported = String;

type Read<T> = Result<T, Unsupported>;

/// The class of `ast` that a declaration is given to a macro as, and what is
/// written before it. `None` for a node that no macro can go on.
fn declaration(tree: &FileTree, node: AnyId) -> Option<(&'static str, List<AnyDoc>)> {
    Some(match node {
        AnyId::FunctionDef(id) => ("Function", tree.get(id).docs),
        AnyId::MethodSig(id) => ("Function", tree.get(id).docs),
        AnyId::ClassDef(id) => ("Class", tree.get(id).docs),
        AnyId::EnumDef(id) => ("Enum", tree.get(id).docs),
        AnyId::InterfaceDef(id) => ("Interface", tree.get(id).docs),
        AnyId::ImplementsFor(id) => ("Implements", tree.get(id).docs),
        AnyId::ImplementsBlock(id) => ("Implements", tree.get(id).docs),
        AnyId::TypeAliasDef(id) => ("TypeAlias", tree.get(id).docs),
        AnyId::LetItem(id) => ("Let", tree.get(id).docs),
        AnyId::TestDef(id) => ("Test", tree.get(id).docs),
        AnyId::AssocTypeDecl(id) => ("AssocType", tree.get(id).docs),
        AnyId::AssocTypeDef(id) => ("AssocType", tree.get(id).docs),
        _ => return None,
    })
}

/// A declaration with a `#[...]`.
pub(crate) struct Annotated {
    pub(crate) node: AnyNodeId,
    /// The class of `ast` that it is.
    pub(crate) kind: &'static str,
    pub(crate) range: TextRange,
    /// The first `#[...]`, which runs before the others.
    pub(crate) attribute: Id<MacroAttribute>,
    /// Those below it.
    pub(crate) others: Vec<Id<MacroAttribute>>,
}

/// What a function and a method without a body have in common.
struct Signature {
    docs: List<AnyDoc>,
    /// The first word of it.
    first: TokenIdx,
    name: Id<Name>,
    generics: Option<Id<GenericParamList>>,
    params: Result<Id<ParamList>, Missing>,
    ret: Result<Id<ReturnType>, Missing>,
    lends: Option<Id<LendsClause>>,
    throws: Option<Id<ThrowsClause>>,
    body: Option<TextRange>,
}

pub(crate) struct Reader<'t> {
    pub(crate) tree: &'t FileTree,
    /// The macro that is given the declaration, which it does not see.
    without: Option<Id<MacroAttribute>>,
}

impl<'t> Reader<'t> {
    pub(crate) fn new(tree: &'t FileTree) -> Self {
        Self {
            tree,
            without: None,
        }
    }

    /// The text range of a node, from its first token to its last.
    pub(crate) fn range(&self, node: AnyNodeId) -> TextRange {
        let span = TreeWalk::span(self.tree.arenas(), node);
        self.tree.tokens().text_range(span)
    }

    pub(crate) fn range_of<T: NodeKindOf>(&self, id: Id<T>) -> TextRange {
        self.range(AnyNodeId::of(id))
    }

    fn token(&self, token: TokenIdx) -> TextRange {
        self.tree.tokens().range(token)
    }

    pub(crate) fn text(&self, range: TextRange) -> &'t str {
        &self.tree.text()[range]
    }

    /// The declarations at or under `node` with a `#[...]` that are not in another
    /// one with a `#[...]`, in source order.
    pub(crate) fn annotated(&self, node: AnyNodeId) -> Vec<Annotated> {
        let mut out: Vec<Annotated> = Vec::new();
        nodes_where(self.tree, node, |node| {
            let Some((kind, docs)) = declaration(self.tree, node.typed()) else {
                return node == self.tree.root_id();
            };
            let mut macros = self.tree.list(docs).iter().filter_map(|doc| match doc {
                AnyDoc::Macro(id) => Some(*id),
                _ => None,
            });
            let Some(attribute) = macros.next() else {
                return true;
            };
            let range = self.range(node);
            out.push(Annotated {
                node,
                kind,
                range,
                attribute,
                others: macros.collect(),
            });
            false
        });
        out.sort_by_key(|one| one.range.start());
        out
    }

    /// `node` without `attribute`, which is the macro it is given to.
    pub(crate) fn json(&self, node: AnyNodeId, attribute: Id<MacroAttribute>) -> Read<Value> {
        let reader = Self {
            tree: self.tree,
            without: Some(attribute),
        };
        reader.declaration(node)
    }

    // ── Declarations ────────────────────────────────────────────────────────

    fn declaration(&self, node: AnyNodeId) -> Read<Value> {
        let tree = self.tree;
        match node.typed() {
            AnyId::FunctionDef(id) => self.function(id),
            AnyId::MethodSig(id) => self.method_signature(id),
            AnyId::AssocTypeDecl(id) => self.declared_type(id),
            AnyId::AssocTypeDef(id) => self.defined_type(id),
            AnyId::ImplementsBlock(id) => self.implements_block(id),
            AnyId::ClassDef(id) => self.class(id),
            AnyId::EnumDef(id) => self.enumeration(id),
            AnyId::InterfaceDef(id) => self.interface(id),
            AnyId::ImplementsFor(id) => {
                let node = tree.get(id);
                let first = node.default_kw.map_or(node.kw.idx, |kw| kw.idx);
                self.implements(
                    node.docs,
                    self.token(first).cover(self.token(node.kw.idx)),
                    node.generics,
                    node.target,
                    Some(node.self_ty),
                    node.members,
                )
            }
            AnyId::TypeAliasDef(id) => {
                let node = tree.get(id);
                let parts = json!({
                    "generics": self.generics(node.generics)?,
                    "type": self.part(node.ty)?,
                });
                self.named(node.docs, node.kw.idx, node.name, parts)
            }
            AnyId::LetItem(id) => {
                let node = tree.get(id);
                let stmt = tree.get(node.stmt);
                let AnyPattern::Binding(pattern) = present(stmt.pattern)? else {
                    return Err("a macro cannot go on a pattern".to_string());
                };
                let pattern = tree.get(pattern);
                let parts = json!({
                    "type": self.optional(pattern.ascription, |ascription| ascription.pattern)?,
                    "value": self.part(stmt.init)?,
                });
                self.named(node.docs, stmt.introducer.kw.idx, Ok(pattern.name), parts)
            }
            AnyId::TestDef(id) => {
                let node = tree.get(id);
                let runners = (node.with)
                    .map_or(&[][..], |with| tree.list(tree.get(with).items))
                    .iter()
                    .map(|runner| self.part(Ok(runner.item)))
                    .collect::<Read<Vec<Value>>>()?;
                let parts = json!({ "runners": runners, "body": self.part(node.body)? });
                self.named(node.docs, node.kw.idx, node.name, parts)
            }
            _ => unreachable!("only the nodes of `declaration` can have a macro"),
        }
    }

    /// `parts` with what most declarations have: a name, docs, and as `_head` all else
    /// that is before the name, starting at the token `first`.
    fn named(
        &self,
        docs: List<AnyDoc>,
        first: TokenIdx,
        name: Result<impl NodeUnionOrId, Missing>,
        mut parts: Value,
    ) -> Read<Value> {
        let name = self.range(present(name)?.any());
        // Tags that are a part of their own are not in the head too.
        let mut head = self.other_lines(docs, parts.get("tags").is_none());
        head.push(self.piece(TextRange::new(self.token(first).start(), name.start())));
        parts["name"] = self.code(name);
        parts["docs"] = self.docs(docs);
        parts["_head"] = source(&head);
        Ok(parts)
    }

    fn function(&self, id: Id<FunctionDef>) -> Read<Value> {
        let node = self.tree.get(id);
        if node.macro_kw.is_some() {
            return Err("a macro cannot go on a macro".to_string());
        }
        let (first, body) = match (node.modifier, node.body) {
            (None, Some(Ok(AnyFunctionBody::Expr(code)))) => (
                node.inline_kw.map_or(node.kw.idx, |kw| kw.idx),
                Some(self.range_of(code)),
            ),
            (Some(modifier), None) => (modifier.idx, None),
            _ => return Err(syntax_error()),
        };
        self.signature(&Signature {
            docs: node.docs,
            first,
            name: present(node.name)?,
            generics: node.generics,
            params: node.params,
            ret: node.ret,
            lends: node.lends,
            throws: node.throws,
            body,
        })
    }

    /// A method of an interface without a body.
    fn method_signature(&self, id: Id<MethodSig>) -> Read<Value> {
        let node = self.tree.get(id);
        self.signature(&Signature {
            docs: node.docs,
            first: node.inline_kw.map_or(node.kw.idx, |kw| kw.idx),
            name: present(node.name)?,
            generics: node.generics,
            params: node.params,
            ret: node.ret,
            lends: node.lends,
            throws: node.throws,
            body: None,
        })
    }

    fn signature(&self, one: &Signature) -> Read<Value> {
        let tree = self.tree;
        let params = tree
            .list(tree.get(present(one.params)?).params)
            .iter()
            .map(|param| {
                let param = tree.get(param.item);
                let default = |id: Id<DefaultValue>| tree.get(id).value;
                let mode = param.modifier.map(|modifier| tree.token_text(modifier.idx));
                Ok(json!({
                    "mode": mode,
                    "name": self.part(Ok(param.name))?,
                    "type": self.optional(param.ascription, |ty| tree.get(ty).ty)?,
                    "default": self.optional(param.default, default)?,
                }))
            })
            .collect::<Read<Vec<Value>>>()?;
        let name = self.range_of(one.name);
        let class = (tree.arenas().ids::<ClassDef>())
            .find(|class| self.range_of(*class).contains_range(name))
            .map(|class| present(tree.get(class).name))
            .transpose()?;
        let target = (tree.arenas().ids::<ImplementsFor>())
            .find(|block| self.range_of(*block).contains_range(name))
            .and_then(|block| tree.get(block).self_ty.ok());
        let class = match target {
            Some(AnyType::Path(path)) => {
                let path = tree.get(path);
                Some(match tree.list(path.segments).last() {
                    Some(segment) => present(segment.name)?,
                    None => path.head,
                })
            }
            _ => class,
        };
        let lends = match one.lends {
            Some(id) => {
                let clause = tree.get(id);
                present(clause.l)?;
                present(clause.r)?;
                source(&[self.piece(self.range_of(id))])
            }
            None => Value::Null,
        };
        let body: Vec<Value> = one.body.iter().map(|body| self.piece(*body)).collect();
        let parts = json!({
            "class_name": self.optional(class, Ok)?,
            "generics": self.generics(one.generics)?,
            "params": params,
            "returns": self.part(tree.get(present(one.ret)?).ty)?,
            "throws": self.optional(one.throws, |throws| tree.get(throws).ty)?,
            "body": { "_source": source(&body) },
            "_lends": lends,
        });
        self.named(one.docs, one.first, Ok(one.name), parts)
    }

    fn generics(&self, list: Option<Id<GenericParamList>>) -> Read<Vec<Value>> {
        let tree = self.tree;
        list.map_or(&[][..], |list| tree.list(tree.get(list).params))
            .iter()
            .map(|param| {
                let param = tree.get(param.item);
                let mut bounds = Vec::new();
                if let Some(id) = param.bounds {
                    bounds.push(self.part(tree.get(id).first)?);
                    for arm in tree.list(tree.get(id).rest) {
                        bounds.push(self.part(arm.ty)?);
                    }
                }
                Ok(json!({ "name": self.part(Ok(param.name))?, "bounds": bounds }))
            })
            .collect()
    }

    fn class(&self, id: Id<ClassDef>) -> Read<Value> {
        let node = self.tree.get(id);
        if node.rust.is_some() {
            return Err("a macro cannot go on a `rust` class".to_string());
        }
        let mut fields = Vec::new();
        let mut methods = Vec::new();
        let mut implements = Vec::new();
        for &member in self.tree.list(node.members) {
            match member {
                AnyClassMember::Field(id) => fields.push(self.field(id)?),
                AnyClassMember::Method(id) => methods.push(self.function(id)?),
                AnyClassMember::Implements(id) => implements.push(self.implements_block(id)?),
                AnyClassMember::Bogus(_) => return Err(syntax_error()),
            }
        }
        let parts = json!({
            "generics": self.generics(node.generics)?,
            "fields": fields,
            "methods": methods,
            "implements": implements,
            "tags": self.tags(node.docs)?,
        });
        self.named(node.docs, node.kw.idx, node.name, parts)
    }

    fn field(&self, id: Id<Field>) -> Read<Value> {
        let field = self.tree.get(id);
        Ok(json!({
            "name": self.part(Ok(field.name))?,
            "type": self.part(field.ty)?,
            "is_mut": field.mut_kw.is_some(),
            "docs": self.docs(field.docs),
            "tags": self.tags(field.docs)?,
            "_head": source(&self.other_lines(field.docs, false)),
        }))
    }

    fn enumeration(&self, id: Id<EnumDef>) -> Read<Value> {
        let node = self.tree.get(id);
        let mut variants = Vec::new();
        for &member in self.tree.list(node.members) {
            let AnyEnumMember::Variant(id) = member else {
                return Err(syntax_error());
            };
            let variant = self.tree.get(id);
            variants.push(json!({
                "name": self.part(Ok(variant.name))?,
                "docs": self.docs(variant.docs),
                "tags": self.tags(variant.docs)?,
                "_head": source(&self.other_lines(variant.docs, false)),
            }));
        }
        let parts = json!({
            "variants": variants,
            "tags": self.tags(node.docs)?,
        });
        self.named(node.docs, node.kw.idx, node.name, parts)
    }

    fn interface(&self, id: Id<InterfaceDef>) -> Read<Value> {
        let tree = self.tree;
        let node = tree.get(id);
        let parents = match node.requires {
            Some(clause) => tree.list(present(tree.get(clause).types)?.as_list()),
            None => &[],
        };
        let parents = (parents.iter())
            .map(|ty| self.part(Ok(ty.item)))
            .collect::<Read<Vec<Value>>>()?;
        let mut types = Vec::new();
        let mut fields = Vec::new();
        let mut methods = Vec::new();
        for &member in tree.list(node.members) {
            match member {
                AnyInterfaceMember::AssocType(id) => types.push(self.declared_type(id)?),
                AnyInterfaceMember::Field(id) => fields.push(self.field(id)?),
                AnyInterfaceMember::MethodSig(id) => methods.push(self.method_signature(id)?),
                AnyInterfaceMember::Method(id) => methods.push(self.function(id)?),
                AnyInterfaceMember::Bogus(_) => return Err(syntax_error()),
            }
        }
        let parts = json!({
            "generics": self.generics(node.generics)?,
            "parents": parents,
            "types": types,
            "fields": fields,
            "methods": methods,
        });
        self.named(node.docs, node.kw.idx, node.name, parts)
    }

    /// `type Item extends Bound = Default` in an interface.
    fn declared_type(&self, id: Id<AssocTypeDecl>) -> Read<Value> {
        let node = self.tree.get(id);
        let parts = json!({
            "bound": self.optional(node.bound, |bound| bound.ty)?,
            "type": self.optional(node.default, |default| default.ty)?,
        });
        self.named(node.docs, node.kw.idx, node.name, parts)
    }

    /// `type Item = int` in an `implements`.
    fn defined_type(&self, id: Id<AssocTypeDef>) -> Read<Value> {
        let node = self.tree.get(id);
        let parts = json!({
            "bound": Value::Null,
            "type": self.part(node.ty)?,
        });
        self.named(node.docs, node.kw.idx, node.name, parts)
    }

    fn implements_block(&self, id: Id<ImplementsBlock>) -> Read<Value> {
        let node = self.tree.get(id);
        let keyword = self.token(node.kw.idx);
        self.implements(node.docs, keyword, None, node.target, None, node.members)
    }

    /// Both forms of `implements`, which starts with `keywords`. One in a class has no
    /// `target`.
    fn implements(
        &self,
        docs: List<AnyDoc>,
        keywords: TextRange,
        generics: Option<Id<GenericParamList>>,
        interface: Result<AnyType, Missing>,
        target: Option<Result<AnyType, Missing>>,
        members: List<AnyImplMember>,
    ) -> Read<Value> {
        let tree = self.tree;
        let mut types = Vec::new();
        let mut links = Vec::new();
        let mut methods = Vec::new();
        for &member in tree.list(members) {
            match member {
                AnyImplMember::AssocType(id) => types.push(self.defined_type(id)?),
                AnyImplMember::FieldLink(id) => {
                    let link = tree.get(id);
                    links.push(json!({
                        "name": self.part(Ok(link.iface_field))?,
                        "class_field": self.part(link.class_field)?,
                        "docs": self.docs(link.docs),
                    }));
                }
                AnyImplMember::Method(id) => methods.push(self.function(id)?),
                AnyImplMember::Field(_) => {
                    return Err(
                        "a field cannot be declared inside `implements`: add a class \
                                field, or link it with `field as class_field`"
                            .to_string(),
                    );
                }
                AnyImplMember::Bogus(_) => return Err(syntax_error()),
            }
        }
        let mut head = self.other_lines(docs, true);
        head.push(self.piece(keywords));
        Ok(json!({
            "interface_type": self.part(interface)?,
            "target": self.optional(target, |target| target)?,
            "docs": self.docs(docs),
            "generics": self.generics(generics)?,
            "types": types,
            "links": links,
            "methods": methods,
            "_head": source(&head),
        }))
    }

    // ── Parts ───────────────────────────────────────────────────────────────

    /// `_Piece` for the text at `range`.
    fn piece(&self, range: TextRange) -> Value {
        piece(self.text(range), i64::from(u32::from(range.start())))
    }

    /// An object whose only field is `_source`: a name, a type, code.
    fn code(&self, range: TextRange) -> Value {
        json!({ "_source": source(&[self.piece(range)]) })
    }

    fn part(&self, node: Result<impl NodeUnionOrId, Missing>) -> Read<Value> {
        Ok(self.code(self.range(present(node)?.any())))
    }

    /// The part that `inner` finds in `node`, or null without one.
    fn optional<T, N: NodeUnionOrId>(
        &self,
        node: Option<T>,
        inner: impl Fn(T) -> Result<N, Missing>,
    ) -> Read<Value> {
        node.map_or(Ok(Value::Null), |node| self.part(inner(node)))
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
    fn other_lines(&self, docs: List<AnyDoc>, tags: bool) -> Vec<Value> {
        let is_other_line = |doc: &&AnyDoc| match doc {
            AnyDoc::Macro(id) => Some(*id) != self.without,
            AnyDoc::Attribute(_) => tags,
            AnyDoc::Directive(_) => true,
            _ => false,
        };
        (self.tree.list(docs).iter().filter(is_other_line))
            .flat_map(|doc| {
                let line = self.piece(self.range(doc.node_id()));
                [piece("\n", -1), line, piece("\n", -1)]
            })
            .collect()
    }

    fn tags(&self, docs: List<AnyDoc>) -> Read<Vec<Value>> {
        let tree = self.tree;
        let mut tags = Vec::new();
        for doc in tree.list(docs) {
            let AnyDoc::Attribute(id) = *doc else {
                continue;
            };
            let args = (tree.get(id).args)
                .map_or(&[][..], |args| tree.list(tree.get(args).args))
                .iter()
                .map(|arg| {
                    let arg = tree.get(arg.item);
                    Ok(json!({
                        "name": self.optional(arg.label, |label| Ok(label.name))?,
                        "value": self.part(arg.value)?,
                    }))
                })
                .collect::<Read<Vec<Value>>>()?;
            tags.push(json!({ "name": self.part(tree.get(id).path)?, "args": args }));
        }
        Ok(tags)
    }
}

/// `_Source` of the `ast` package.
fn source(pieces: &[Value]) -> Value {
    json!({ "pieces": pieces })
}

/// `_Piece` of the `ast` package, for text that is in no quote.
fn piece(text: &str, at: i64) -> Value {
    json!({ "text": text, "file": "", "hash": "", "at": at })
}

/// What a field of a node can hold: one kind of node, or one of several.
trait NodeUnionOrId {
    fn any(self) -> AnyNodeId;
}

impl<T: NodeKindOf> NodeUnionOrId for Id<T> {
    fn any(self) -> AnyNodeId {
        AnyNodeId::of(self)
    }
}

macro_rules! unions {
    ($($union:ty)*) => {$(
        impl NodeUnionOrId for $union {
            fn any(self) -> AnyNodeId {
                self.node_id()
            }
        }
    )*};
}
unions!(AnyExpr AnyType AnyPattern);

/// `node` and every node under it.
pub(crate) fn nodes_under(tree: &FileTree, node: AnyNodeId) -> impl Iterator<Item = AnyId> {
    baml_syntax::index::descendants(tree, node).map(AnyNodeId::typed)
}

/// `node` and the nodes under it, without those under a node that `enter` says
/// no to.
pub(crate) fn nodes_where(
    tree: &FileTree,
    node: AnyNodeId,
    mut enter: impl FnMut(AnyNodeId) -> bool,
) -> Vec<AnyId> {
    struct Children(Vec<AnyNodeId>);
    impl Visitor for Children {
        fn node(&mut self, _field: &'static str, id: AnyNodeId) {
            self.0.push(id);
        }
        fn token(&mut self, _field: &'static str, _token: TokenIdx) {}
        fn range(&mut self, _field: &'static str, _range: TokenRange) {}
        fn missing(&mut self, _field: &'static str, _missing: Missing) {}
    }
    let mut pending = Children(vec![node]);
    let mut out = Vec::new();
    while let Some(id) = pending.0.pop() {
        out.push(id.typed());
        if enter(id) {
            TreeWalk::walk_node(tree.arenas(), id, &mut pending);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn read_first_annotated(source: &str) -> Value {
        let parsed = baml_parser::parse(source);
        assert!(
            parsed.errors.is_empty(),
            "unexpected parse errors: {:?}",
            parsed.errors
        );
        let reader = Reader::new(&parsed.tree);
        let annotated = reader.annotated(parsed.tree.root_id());
        assert_eq!(annotated.len(), 1, "expected 1 annotated declaration");
        let first = &annotated[0];
        reader
            .json(first.node, first.attribute)
            .expect("declaration reads cleanly")
    }

    #[test]
    fn param_modes_and_receiver_modes_are_preserved() {
        let value = read_first_annotated(
            r#"
class Box {
    #[m]
    function update(mut self, a: int, own b: string, mut c: int[], last d: int = 1) -> void {
    }
}
"#,
        );
        let params = value["params"].as_array().expect("params array");
        let modes: Vec<Option<&str>> = params.iter().map(|p| p["mode"].as_str()).collect();
        assert_eq!(
            modes,
            vec![Some("mut"), None, Some("own"), Some("mut"), Some("last")]
        );
    }

    #[test]
    fn lends_clause_is_preserved_on_function_and_interface_method() {
        let func = read_first_annotated(
            r#"
#[m]
function borrow_first(mut self, a: int[]) -> int lends mut { mut self, a } throws never {
    0
}
"#,
        );
        assert_eq!(
            func["_lends"]["pieces"][0]["text"].as_str(),
            Some("lends mut { mut self, a }")
        );

        let iface = read_first_annotated(
            r#"
#[m]
interface View {
    function get(self) -> int lends { self } throws never;
    function plain(self) -> int throws never;
}
"#,
        );
        let methods = iface["methods"].as_array().expect("methods array");
        assert_eq!(
            methods[0]["_lends"]["pieces"][0]["text"].as_str(),
            Some("lends { self }")
        );
        assert!(methods[1]["_lends"].is_null());
    }

    #[test]
    fn field_mutability_is_preserved_on_class_and_interface() {
        let class = read_first_annotated(
            r#"
#[m]
class Counter {
    id: int,
    mut count: int,
}
"#,
        );
        let fields = class["fields"].as_array().expect("fields array");
        assert_eq!(fields[0]["is_mut"].as_bool(), Some(false));
        assert_eq!(fields[1]["is_mut"].as_bool(), Some(true));

        let iface = read_first_annotated(
            r#"
#[m]
interface HasCount {
    mut count: int,
}
"#,
        );
        let iface_fields = iface["fields"].as_array().expect("fields array");
        assert_eq!(iface_fields[0]["is_mut"].as_bool(), Some(true));
    }
}
