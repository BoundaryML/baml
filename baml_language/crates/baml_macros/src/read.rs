//! A declaration as the JSON of its class in the `baml.ast` namespace.

use baml_syntax::{
    nodes::{
        AnyClassMember, AnyDoc, AnyEnumMember, AnyExpr, AnyFunctionBody, AnyId, AnyImplMember,
        AnyInterfaceMember, AnyPattern, AnyType, AssocTypeDecl, AssocTypeDef, ClassDef,
        DefaultValue, EnumDef, Field, FileTree, FunctionDef, GenericParamList, ImplementsBlock,
        ImplementsFor, InterfaceDef, MacroAttribute, MethodSig, ParamList, ReturnType,
        ThrowsClause,
    },
    token::TokenIdx,
    tree::{AnyNodeId, Id, List, Missing, NodeKindOf, NodeUnion, TokenRange, TreeWalk, Visitor},
};
use serde_json::{Value, json};
use text_size::{TextRange, TextSize};

/// Why a declaration cannot be given to a macro.
type Unsupported = String;

type Read<T> = Result<T, Unsupported>;

/// The class of `baml.ast` that a declaration is given to a macro as, and what is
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
    /// The class of `baml.ast` that it is.
    pub(crate) kind: &'static str,
    pub(crate) range: TextRange,
    /// The first `#[...]`, which runs before the others.
    pub(crate) attribute: Id<MacroAttribute>,
    /// Those below it.
    pub(crate) others: Vec<Id<MacroAttribute>>,
}

/// What a function and a method without a body have in common.
struct Signature {
    range: TextRange,
    docs: List<AnyDoc>,
    name: TextRange,
    generics: Option<Id<GenericParamList>>,
    params: Result<Id<ParamList>, Missing>,
    ret: Result<Id<ReturnType>, Missing>,
    throws: Option<Id<ThrowsClause>>,
    head: Vec<Value>,
    /// All from the first word to the name.
    keywords: Vec<Value>,
    body: Value,
}

/// What the two forms of `implements` have in common.
struct Implementation {
    docs: List<AnyDoc>,
    /// `default`, or the keyword without it.
    first: TokenIdx,
    keyword: TokenIdx,
    generics: Option<Id<GenericParamList>>,
    interface: Result<AnyType, Missing>,
    /// `None` for a block in a class.
    target: Option<Result<AnyType, Missing>>,
    members: List<AnyImplMember>,
    without: Option<Id<MacroAttribute>>,
}

pub(crate) struct Reader<'t> {
    pub(crate) tree: &'t FileTree,
}

impl<'t> Reader<'t> {
    pub(crate) fn new(tree: &'t FileTree) -> Self {
        Self { tree }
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
        let tree = self.tree;
        let without = Some(attribute);
        match node.typed() {
            AnyId::FunctionDef(id) => self.function(id, without),
            AnyId::MethodSig(id) => self.method_signature(id, without),
            AnyId::AssocTypeDecl(id) => self.declared_type(id, without),
            AnyId::AssocTypeDef(id) => self.defined_type(id, without),
            AnyId::ImplementsBlock(id) => self.implements_block(id, without),
            AnyId::ClassDef(id) => self.class(id, attribute),
            AnyId::EnumDef(id) => self.enumeration(id, attribute),
            AnyId::InterfaceDef(id) => self.interface(id, attribute),
            AnyId::ImplementsFor(id) => {
                let node = tree.get(id);
                self.implements(&Implementation {
                    docs: node.docs,
                    first: node.default_kw.map_or(node.kw.idx, |kw| kw.idx),
                    keyword: node.kw.idx,
                    generics: node.generics,
                    interface: node.target,
                    target: Some(node.self_ty),
                    members: node.members,
                    without,
                })
            }
            AnyId::TypeAliasDef(id) => {
                let node = tree.get(id);
                let name = self.range_of(present(node.name)?);
                Ok(json!({
                    "name": self.code(name),
                    "docs": self.docs(node.docs),
                    "generics": self.generics(node.generics)?,
                    "type": self.part(node.ty)?,
                    "_head": self.head(node.docs, node.kw.idx, name, without, true),
                }))
            }
            AnyId::LetItem(id) => {
                let node = tree.get(id);
                let stmt = tree.get(node.stmt);
                let AnyPattern::Binding(pattern) = present(stmt.pattern)? else {
                    return Err("a macro cannot go on a pattern".to_string());
                };
                let pattern = tree.get(pattern);
                let name = self.range_of(pattern.name);
                Ok(json!({
                    "name": self.code(name),
                    "docs": self.docs(node.docs),
                    "type": self.optional(pattern.ascription, |ascription| ascription.pattern)?,
                    "value": self.part(stmt.init)?,
                    "_head": self.head(node.docs, stmt.introducer.idx, name, without, true),
                }))
            }
            AnyId::TestDef(id) => {
                let node = tree.get(id);
                let name = self.range(present(node.name)?.node_id());
                let runners = (node.with)
                    .map_or(&[][..], |with| tree.list(tree.get(with).items))
                    .iter()
                    .map(|runner| self.part(Ok(runner.item)))
                    .collect::<Read<Vec<Value>>>()?;
                Ok(json!({
                    "name": self.code(name),
                    "docs": self.docs(node.docs),
                    "runners": runners,
                    "body": self.part(node.body)?,
                    "_head": self.head(node.docs, node.kw.idx, name, without, true),
                }))
            }
            _ => unreachable!("only the nodes of `declaration` can have a macro"),
        }
    }

    // ── Declarations ────────────────────────────────────────────────────────

    fn function(&self, id: Id<FunctionDef>, without: Option<Id<MacroAttribute>>) -> Read<Value> {
        let tree = self.tree;
        let node = tree.get(id);
        if node.macro_kw.is_some() {
            return Err("a macro cannot go on a macro".to_string());
        }
        let name = self.range_of(present(node.name)?);
        let mut head = self.other_lines(node.docs, without, true);
        let mut keywords = Vec::new();
        let body = match (node.modifier, node.body) {
            (None, Some(Ok(AnyFunctionBody::Expr(body)))) => {
                let first = node.inline_kw.map_or(node.kw.idx, |kw| kw.idx);
                keywords.extend(self.between(self.token(first).start(), name.start()));
                vec![self.piece(self.range_of(body))]
            }
            (Some(modifier), None) => {
                // `//rust:async` goes with the `rust`.
                head = self.lines(node.docs, |doc| match doc {
                    AnyDoc::Macro(id) => Some(id) != without,
                    AnyDoc::Attribute(_) => true,
                    _ => false,
                });
                keywords = self.lines(node.docs, |doc| matches!(doc, AnyDoc::Directive(_)));
                keywords.extend(self.between(self.token(modifier.idx).start(), name.start()));
                vec![]
            }
            _ => return Err(syntax_error()),
        };
        self.signature(&Signature {
            range: self.range_of(id),
            docs: node.docs,
            name,
            generics: node.generics,
            params: node.params,
            ret: node.ret,
            throws: node.throws,
            head,
            keywords,
            body: Value::Array(body),
        })
    }

    /// A method of an interface without a body.
    fn method_signature(
        &self,
        id: Id<MethodSig>,
        without: Option<Id<MacroAttribute>>,
    ) -> Read<Value> {
        let node = self.tree.get(id);
        let first = node.inline_kw.map_or(node.kw.idx, |kw| kw.idx);
        let name = self.range_of(present(node.name)?);
        self.signature(&Signature {
            range: self.range_of(id),
            docs: node.docs,
            name,
            generics: node.generics,
            params: node.params,
            ret: node.ret,
            throws: node.throws,
            head: self.other_lines(node.docs, without, true),
            keywords: self.between(self.token(first).start(), name.start()).into(),
            body: Value::Array(vec![]),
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
                Ok(json!({
                    "name": self.part(Ok(param.name))?,
                    "type": self.optional(param.ascription, |ty| tree.get(ty).ty)?,
                    "default": self.optional(param.default, default)?,
                }))
            })
            .collect::<Read<Vec<Value>>>()?;
        let class = (tree.arenas().ids::<ClassDef>())
            .find(|class| self.range_of(*class).contains_range(one.range))
            .map(|class| present(tree.get(class).name))
            .transpose()?
            .map(|name| self.code(self.range_of(name)));
        let target = (tree.arenas().ids::<ImplementsFor>())
            .find(|block| self.range_of(*block).contains_range(one.range))
            .and_then(|block| tree.get(block).self_ty.ok());
        let class = match target {
            Some(AnyType::Path(path)) => {
                let path = tree.get(path);
                let name = match tree.list(path.segments).last() {
                    Some(segment) => present(segment.name)?,
                    None => path.head,
                };
                Some(self.code(self.range_of(name)))
            }
            _ => class,
        };
        Ok(json!({
            "name": self.code(one.name),
            "class_name": class,
            "docs": self.docs(one.docs),
            "generics": self.generics(one.generics)?,
            "params": params,
            "returns": self.part(tree.get(present(one.ret)?).ty)?,
            "throws": self.optional(one.throws, |throws| tree.get(throws).ty)?,
            "body": { "_pieces": one.body },
            "_head": one.head,
            "_keywords": one.keywords,
        }))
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

    fn class(&self, id: Id<ClassDef>, attribute: Id<MacroAttribute>) -> Read<Value> {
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
                AnyClassMember::Method(id) => methods.push(self.function(id, None)?),
                AnyClassMember::Implements(id) => {
                    implements.push(self.implements_block(id, None)?);
                }
                AnyClassMember::Bogus(_) => return Err(syntax_error()),
            }
        }
        let name = self.range_of(present(node.name)?);
        Ok(json!({
            "name": self.code(name),
            "docs": self.docs(node.docs),
            "generics": self.generics(node.generics)?,
            "fields": fields,
            "methods": methods,
            "implements": implements,
            "tags": self.tags(node.docs)?,
            "_head": self.head(node.docs, node.kw.idx, name, Some(attribute), false),
        }))
    }

    fn field(&self, id: Id<Field>) -> Read<Value> {
        let field = self.tree.get(id);
        Ok(json!({
            "name": self.part(Ok(field.name))?,
            "type": self.part(field.ty)?,
            "docs": self.docs(field.docs),
            "tags": self.tags(field.docs)?,
            "_macros": self.other_lines(field.docs, None, false),
        }))
    }

    fn enumeration(&self, id: Id<EnumDef>, attribute: Id<MacroAttribute>) -> Read<Value> {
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
                "_macros": self.other_lines(variant.docs, None, false),
            }));
        }
        let name = self.range_of(present(node.name)?);
        Ok(json!({
            "name": self.code(name),
            "docs": self.docs(node.docs),
            "variants": variants,
            "tags": self.tags(node.docs)?,
            "_head": self.head(node.docs, node.kw.idx, name, Some(attribute), false),
        }))
    }

    fn interface(&self, id: Id<InterfaceDef>, attribute: Id<MacroAttribute>) -> Read<Value> {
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
                AnyInterfaceMember::AssocType(id) => types.push(self.declared_type(id, None)?),
                AnyInterfaceMember::Field(id) => fields.push(self.field(id)?),
                AnyInterfaceMember::MethodSig(id) => {
                    methods.push(self.method_signature(id, None)?);
                }
                AnyInterfaceMember::Method(id) => methods.push(self.function(id, None)?),
                AnyInterfaceMember::Bogus(_) => return Err(syntax_error()),
            }
        }
        let name = self.range_of(present(node.name)?);
        Ok(json!({
            "name": self.code(name),
            "docs": self.docs(node.docs),
            "generics": self.generics(node.generics)?,
            "parents": parents,
            "types": types,
            "fields": fields,
            "methods": methods,
            "_head": self.head(node.docs, node.kw.idx, name, Some(attribute), true),
        }))
    }

    /// `type Item extends Bound = Default` in an interface.
    fn declared_type(
        &self,
        id: Id<AssocTypeDecl>,
        without: Option<Id<MacroAttribute>>,
    ) -> Read<Value> {
        let node = self.tree.get(id);
        let name = self.range_of(present(node.name)?);
        Ok(json!({
            "name": self.code(name),
            "docs": self.docs(node.docs),
            "bound": self.optional(node.bound, |bound| bound.ty)?,
            "type": self.optional(node.default, |default| default.ty)?,
            "_head": self.head(node.docs, node.kw.idx, name, without, true),
        }))
    }

    /// `type Item = int` in an `implements`.
    fn defined_type(
        &self,
        id: Id<AssocTypeDef>,
        without: Option<Id<MacroAttribute>>,
    ) -> Read<Value> {
        let node = self.tree.get(id);
        let name = self.range_of(present(node.name)?);
        Ok(json!({
            "name": self.code(name),
            "docs": self.docs(node.docs),
            "bound": Value::Null,
            "type": self.part(node.ty)?,
            "_head": self.head(node.docs, node.kw.idx, name, without, true),
        }))
    }

    fn implements_block(
        &self,
        id: Id<ImplementsBlock>,
        without: Option<Id<MacroAttribute>>,
    ) -> Read<Value> {
        let node = self.tree.get(id);
        self.implements(&Implementation {
            docs: node.docs,
            first: node.kw.idx,
            keyword: node.kw.idx,
            generics: None,
            interface: node.target,
            target: None,
            members: node.members,
            without,
        })
    }

    fn implements(&self, one: &Implementation) -> Read<Value> {
        let tree = self.tree;
        let mut types = Vec::new();
        let mut links = Vec::new();
        let mut methods = Vec::new();
        for &member in tree.list(one.members) {
            match member {
                AnyImplMember::AssocType(id) => types.push(self.defined_type(id, None)?),
                AnyImplMember::FieldLink(id) => {
                    let link = tree.get(id);
                    links.push(json!({
                        "name": self.part(Ok(link.iface_field))?,
                        "class_field": self.part(link.class_field)?,
                        "docs": self.docs(link.docs),
                    }));
                }
                AnyImplMember::Method(id) => methods.push(self.function(id, None)?),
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
        let mut head = self.other_lines(one.docs, one.without, true);
        let (first, keyword) = (self.token(one.first), self.token(one.keyword));
        head.extend(self.between(first.start(), keyword.end()));
        Ok(json!({
            "interface_type": self.part(one.interface)?,
            "target": self.optional(one.target, |target| target)?,
            "docs": self.docs(one.docs),
            "generics": self.generics(one.generics)?,
            "types": types,
            "links": links,
            "methods": methods,
            "_head": head,
        }))
    }

    // ── Parts ───────────────────────────────────────────────────────────────

    /// `_Piece` for the text at `range`.
    fn piece(&self, range: TextRange) -> Value {
        piece(self.text(range), i64::from(u32::from(range.start())))
    }

    /// An object whose only field is `_pieces`: a name, a type, code.
    fn code(&self, range: TextRange) -> Value {
        json!({ "_pieces": [self.piece(range)] })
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

    fn between(&self, start: TextSize, end: TextSize) -> [Value; 1] {
        [self.piece(TextRange::new(start, end))]
    }

    /// Everything before the `name` of a declaration but its docs and `without`:
    /// its [`Self::other_lines`], and what starts at the token `first`.
    fn head(
        &self,
        docs: List<AnyDoc>,
        first: TokenIdx,
        name: TextRange,
        without: Option<Id<MacroAttribute>>,
        tags: bool,
    ) -> Vec<Value> {
        let mut head = self.other_lines(docs, without, tags);
        head.extend(self.between(self.token(first).start(), name.start()));
        head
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
        self.lines(docs, |doc| match doc {
            AnyDoc::Macro(id) => Some(id) != without,
            AnyDoc::Attribute(_) => tags,
            AnyDoc::Directive(_) => true,
            _ => false,
        })
    }

    fn lines(&self, docs: List<AnyDoc>, is_wanted: impl Fn(AnyDoc) -> bool) -> Vec<Value> {
        (self.tree.list(docs).iter().filter(|doc| is_wanted(**doc)))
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

/// `_Piece` of the `baml.ast` namespace, for text that is in no quote.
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

impl NodeUnionOrId for AnyExpr {
    fn any(self) -> AnyNodeId {
        self.node_id()
    }
}

impl NodeUnionOrId for AnyType {
    fn any(self) -> AnyNodeId {
        self.node_id()
    }
}

impl NodeUnionOrId for AnyPattern {
    fn any(self) -> AnyNodeId {
        self.node_id()
    }
}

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
