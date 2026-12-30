//! Classifying the cursor: what kind of position is this, and what does the
//! qualifier before it mean?
//!
//! The classification runs on a speculative parse — the file's text with a
//! marker identifier spliced in at the cursor — for the reason rust-analyzer
//! does the same: at a completion position the real text is usually not
//! valid, and a tree parsed from it labels the position by how the parser
//! recovered rather than by what the user is writing. `function f() -> ⎸ {`
//! parses with an EMPTY type node the cursor cannot be found in; with a
//! marker spliced in it is an ordinary type reference.
//!
//! Only offsets STRICTLY BEFORE the cursor are shared between the two texts.
//! The classification hands the RESOLUTION step such offsets, and the
//! resolution reads the real file's recorded facts — which is what makes it
//! safe to classify on one tree and resolve on the other.
//!
//! Resolution happens HERE, not in a provider: deciding what the `.` before
//! the cursor reads from is analysis (rust-analyzer's
//! `Qualified::With { resolution }`), and a provider that had to try the
//! readings itself would be re-deriving the position it was handed.

use baml_base::{AttributePosition, SourceFile};
use baml_compiler2_hir::{
    body::BodyOwnerId,
    resolve::{NamespaceMember, namespace_members_at},
};
use baml_compiler2_hir_ty::extern_loc::DefinitionRef;
use baml_syntax::{
    index::TreeIndex,
    nodes::{
        Arg, ArgList, ArrayType, Attribute, BacktickString, Block, ClassDef, EnumDef, EnumVariant,
        Field, FileTree, FunctionDef, FunctionType, ImplementsBlock, ImplementsFor, InterfaceDef,
        LiteralType, Name, ObjectLiteral, OptionalType, ParenType, PathType, QualifiedPath,
        SourceFile as SourceFileNode, TemplateElif, TemplateForOpen, TemplateIfOpen,
        TemplateInterp, UnionType,
    },
    token::{TokenAtOffset, TokenIdx, TokenKind, TokenSet as _, Tokens, sets::StringToken},
    tree::{AnyNodeId, Bogus},
};
use text_size::{TextRange, TextSize};

use crate::{resolve, syntax};

/// The identifier spliced in at the cursor. A plausible identifier (so the
/// parser takes the branch the user is heading for) that no real source would
/// contain (so a classification can find it unambiguously).
const MARKER: &str = "bamlCompletionMarker";

/// Where the cursor is, in the terms providers need.
pub(crate) struct CompletionContext<'db> {
    /// The range an item replaces: the identifier fragment already typed,
    /// empty when the cursor sits right after a `.`.
    pub(crate) source_range: TextRange,
    pub(crate) analysis: CompletionAnalysis<'db>,
}

/// The kind of position, with everything about it already resolved.
pub(crate) enum CompletionAnalysis<'db> {
    /// A name is being written: `<here>`, or `<qualifier>.<here>`.
    Path {
        kind: PathKind,
        /// The resolved dot before the cursor, when there is one. A `None`
        /// qualifier is a bare name.
        qualifier: Option<DotTarget<'db>>,
    },
    /// An argument slot: `f(<here>)`, `f(1, <here>)`. Carries the callee's
    /// resolved position; a slot whose call the checker recorded nothing
    /// for classifies as a bare expression instead.
    CallArgument { call: resolve::CallPosition },
    /// A field slot in an object literal: `Foo { <here> }`, resolved to the
    /// class inference recorded for the literal.
    RecordField {
        literal: resolve::ObjectLiteralPosition<'db>,
    },
    /// An item is being declared: `⎸` at the top of a file or inside a
    /// class/interface/implements body — the declaration keywords the
    /// grammar accepts there.
    Item { container: ItemContainer },
    /// An `@attribute` name, and the positions it may turn out to be at.
    Attribute { positions: Vec<AttributePosition> },
    /// A position no provider knows yet. Additive by construction: an
    /// unclassified position offers nothing rather than guessing.
    Unsupported,
}

/// Which body an item declaration is being written in, which decides the
/// keyword vocabulary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ItemContainer {
    TopLevel,
    Class,
    Interface,
    Impl,
}

/// What a written name at the position IS. The kind selects which view of a
/// [`DotTarget`] a provider offers — the same qualifier means different
/// members in expression and type position — so C3's type positions are a
/// new variant here, not a second qualifier story.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PathKind {
    /// An expression: locals, items, packages, and the keywords that can
    /// start one.
    Expr,
    /// A type is being written: an annotation, a parameter/return type, a
    /// type argument, a bound, a `throws` clause — or a match/catch arm,
    /// because a pattern IS a type (`TYPE_PATTERN` wraps a `TYPE_EXPR`;
    /// BEP-015's membership model makes that literal).
    Type,
    // Item positions arrive with C4.
}

/// What the `.` before the cursor reads a member OF, resolved once.
///
/// BAML's `.` is overloaded three ways where Rust spells two tokens (`.`
/// and `::`), so the one thing every dotted completion needs decided is
/// which reading the prefix takes. The readings are tried in resolution's
/// own order: a typed VALUE claims first, then a TYPE declaration, then a
/// NAMESPACE — and a prefix none of them claim offers nothing.
pub(crate) enum DotTarget<'db> {
    /// A value receiver: `p.` — its inferred type, in the body owner's
    /// param env (a `T extends Compare` receiver has members only because
    /// the owner declared that bound).
    Value {
        owner: BodyOwnerId<'db>,
        receiver: baml_type::Ty,
    },
    /// A type qualifier: `Point.`, `int.`, `baml.iter.Range.` — the
    /// declaration it names.
    Type(DefinitionRef<'db>),
    /// A namespace qualifier: `baml.`, `baml.http.`, `root.ns.`.
    ///
    /// Carries the members rather than the written chain because resolving
    /// a namespace and enumerating it are one query — `namespace_members_at`
    /// answering `None` is precisely what distinguishes a qualifier from a
    /// value — so the target holds what resolution already had in hand.
    Namespace(Vec<NamespaceMember<'db>>),
}

impl<'db> CompletionContext<'db> {
    pub(crate) fn new(
        db: &'db dyn baml_compiler2_hir::Db,
        file: SourceFile,
        offset: TextSize,
    ) -> Option<Self> {
        let text = file.text(db);
        if usize::from(offset) > text.len() {
            return None;
        }
        let spec = speculative_parse(text, offset)?;
        let tokens = spec.tree.tokens();
        let token = match tokens.token_at_offset(spec.marker.start() + TextSize::from(1)) {
            TokenAtOffset::Single(token) => token,
            TokenAtOffset::Between { right, .. } => right,
            TokenAtOffset::None => return None,
        };

        // The fragment already typed is the marker token minus the marker
        // itself — real coordinates, because it ends at the cursor.
        let source_range = if tokens.kind(token) == TokenKind::Word {
            TextRange::new(tokens.range(token).start().min(offset), offset)
        } else {
            TextRange::empty(offset)
        };

        // Classify on the speculative tree, then resolve what the
        // classification located against the real file's recorded facts.
        let position = classify(&spec, token);
        // An accepted attribute replaces the WHOLE name: `@stream.⎸` is one
        // dotted attribute name, and the fragment-only range would splice
        // `stream.stream.done`.
        let source_range = match &position {
            Position::Attribute { name_start, .. } => {
                TextRange::new((*name_start).min(offset), offset)
            }
            _ => source_range,
        };
        let analysis = match position {
            Position::Dotted { dot, kind } => match dot_target(db, file, dot) {
                Some(qualifier) => CompletionAnalysis::Path {
                    kind,
                    qualifier: Some(qualifier),
                },
                None => CompletionAnalysis::Unsupported,
            },
            Position::Type => CompletionAnalysis::Path {
                kind: PathKind::Type,
                qualifier: None,
            },
            // A slot whose call inference recorded nothing for is still an
            // expression position; only the labels are gone.
            Position::ArgumentSlot { open_paren } => match resolve::call_at(db, file, open_paren) {
                Some(call) => CompletionAnalysis::CallArgument { call },
                None => CompletionAnalysis::Path {
                    kind: PathKind::Expr,
                    qualifier: None,
                },
            },
            Position::FieldSlot { literal } => {
                match resolve::object_literal_at(db, file, literal) {
                    Some(literal) => CompletionAnalysis::RecordField { literal },
                    None => CompletionAnalysis::Unsupported,
                }
            }
            Position::Expression => CompletionAnalysis::Path {
                kind: PathKind::Expr,
                qualifier: None,
            },
            Position::Item { container } => CompletionAnalysis::Item { container },
            Position::Attribute { positions, .. } => CompletionAnalysis::Attribute { positions },
            Position::Unsupported => CompletionAnalysis::Unsupported,
        };

        Some(Self {
            source_range,
            analysis,
        })
    }
}

/// The speculative parse: the file's text with [`MARKER`] spliced in at the
/// cursor, its tree, the index over it, and the marker's range within it.
struct Speculative {
    tree: FileTree,
    index: TreeIndex,
    marker: TextRange,
}

impl Speculative {
    fn node_range(&self, id: AnyNodeId) -> TextRange {
        self.tree.tokens().text_range(self.tree.arenas().span(id))
    }

    /// The nodes from the token's owner up to the root; none for trivia.
    fn ancestors_of(&self, token: TokenIdx) -> impl Iterator<Item = AnyNodeId> + '_ {
        self.index
            .token_owner(token)
            .into_iter()
            .flat_map(|owner| self.index.ancestors(owner))
    }
}

/// Parse the file's text with [`MARKER`] spliced in at `offset`.
fn speculative_parse(text: &str, offset: TextSize) -> Option<Speculative> {
    let at = usize::from(offset);
    if !text.is_char_boundary(at) {
        return None;
    }
    // Appending a word to a numeric member makes `t.0.1<marker>` an
    // invalid float token. Replace the slot fragment in the speculative
    // text, keeping the separator's original offset for receiver lookup.
    let digits_start = text[..at]
        .trim_end_matches(|c: char| c.is_ascii_digit())
        .len();
    let start = if digits_start < at && text[..digits_start].ends_with('.') {
        digits_start
    } else {
        at
    };
    let mut faked = String::with_capacity(text.len() + MARKER.len());
    faked.push_str(&text[..start]);
    faked.push_str(MARKER);
    faked.push_str(&text[at..]);
    let tree = baml_parser::parse(&faked).tree;
    let index = TreeIndex::build(&tree);
    Some(Speculative {
        tree,
        index,
        marker: TextRange::at(TextSize::try_from(start).ok()?, TextSize::of(MARKER)),
    })
}

/// The purely syntactic classification, before any resolution. Every offset
/// it carries lies strictly before the cursor, so it is valid in the real
/// file too.
enum Position {
    /// `<something>.<here>` — `dot` is where the `.` begins, which is also
    /// where the prefix's recorded span ends.
    Dotted {
        dot: TextSize,
        kind: PathKind,
    },
    /// A bare name in type position.
    Type,
    /// `f(<here>)` — `open_paren` is where the argument list begins, which
    /// is where the callee's span ends.
    ArgumentSlot {
        open_paren: TextSize,
    },
    /// `Foo { <here> }` — `literal` is an offset inside the literal's
    /// recorded span.
    FieldSlot {
        literal: TextSize,
    },
    /// An item declaration slot.
    Item {
        container: ItemContainer,
    },
    /// An `@attribute` name; `name_start` is where the name begins (after
    /// the `@`), so accepting a dotted name replaces the whole fragment.
    Attribute {
        name_start: TextSize,
        positions: Vec<AttributePosition>,
    },
    Expression,
    Unsupported,
}

/// The declaration an attribute annotates, or `None` where the grammar
/// accepts an attribute the schema table has no position for.
fn attribute_position(spec: &Speculative, attribute: AnyNodeId) -> Option<AttributePosition> {
    let owner = spec.index.parent(attribute)?;
    if owner.cast::<ClassDef>().is_some() {
        Some(AttributePosition::Class)
    } else if owner.cast::<EnumDef>().is_some() {
        Some(AttributePosition::Enum)
    } else if owner.cast::<InterfaceDef>().is_some() {
        Some(AttributePosition::Interface)
    } else if owner.cast::<FunctionDef>().is_some() {
        Some(AttributePosition::Function)
    } else if owner.cast::<Field>().is_some() {
        // A field is a class's or an interface's.
        member_attribute_position(spec.index.parent(owner)?)
    } else if owner.cast::<EnumVariant>().is_some() {
        Some(AttributePosition::EnumVariant)
    } else {
        None
    }
}

/// What an attribute on a member of `body` annotates.
fn member_attribute_position(body: AnyNodeId) -> Option<AttributePosition> {
    if body.cast::<ClassDef>().is_some() {
        Some(AttributePosition::ClassField)
    } else if body.cast::<InterfaceDef>().is_some() {
        Some(AttributePosition::InterfaceField)
    } else if body.cast::<EnumDef>().is_some() {
        Some(AttributePosition::EnumVariant)
    } else {
        None
    }
}

/// The `@` whose dotted name `token` ends: `token` in `@a.b.token`.
fn attribute_at(tokens: &Tokens, token: TokenIdx) -> Option<TokenIdx> {
    let mut name = token;
    loop {
        let previous = tokens.prev_significant(name)?;
        match tokens.kind(previous) {
            TokenKind::At => return Some(previous),
            TokenKind::Dot => name = tokens.prev_significant(previous)?,
            _ => return None,
        }
        // `@.`, a name with its first segment missing.
        if tokens.kind(name) == TokenKind::At {
            return Some(name);
        }
    }
}

/// The name of an attribute no declaration owns. One written before what it
/// will annotate is in a `Bogus`: in a body it will be a member's, which may
/// be a method, and at the top level it may be a class's, an enum's, or a
/// function's. Any other names nothing to
/// offer: one after the member it was meant for.
fn unowned_attribute(spec: &Speculative, token: TokenIdx) -> Option<Position> {
    let tokens = spec.tree.tokens();
    let at = attribute_at(tokens, token)?;
    let starts_with_dot = tokens
        .next_significant(at)
        .is_some_and(|next| tokens.kind(next) == TokenKind::Dot);
    if starts_with_dot {
        return Some(Position::Unsupported);
    }
    let positions = spec
        .ancestors_of(token)
        .find(|id| id.cast::<Bogus>().is_some())
        .and_then(|bogus| spec.index.parent(bogus))
        .and_then(|body| {
            if body.cast::<SourceFileNode>().is_some() {
                Some(vec![
                    AttributePosition::Class,
                    AttributePosition::Enum,
                    AttributePosition::Function,
                ])
            } else if body.cast::<ImplementsBlock>().is_some()
                || body.cast::<ImplementsFor>().is_some()
            {
                Some(vec![AttributePosition::Function])
            } else {
                let member = member_attribute_position(body)?;
                let takes_methods = member != AttributePosition::EnumVariant;
                Some(
                    std::iter::once(member)
                        .chain(takes_methods.then_some(AttributePosition::Function))
                        .collect(),
                )
            }
        });
    Some(
        positions.map_or(Position::Unsupported, |positions| Position::Attribute {
            name_start: tokens.range(at).end(),
            positions,
        }),
    )
}

/// An argument of an attribute no declaration owns, whose tokens are all its
/// `Bogus`'s: an expression, unless a brace says it is part of something the
/// tokens alone don't tell.
fn unowned_attribute_argument(spec: &Speculative, token: TokenIdx) -> Option<Position> {
    let tokens = spec.tree.tokens();
    let bogus = spec
        .ancestors_of(token)
        .find(|id| id.cast::<Bogus>().is_some())?;
    let start = spec.node_range(bogus).start();
    let mut closed = 0usize;
    let mut in_braces = false;
    let mut current = token;
    while let Some(previous) = tokens
        .prev_significant(current)
        .filter(|&previous| tokens.range(previous).start() >= start)
    {
        current = previous;
        match tokens.kind(current) {
            TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => closed += 1,
            TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace if closed > 0 => {
                closed -= 1;
            }
            TokenKind::LBrace => in_braces = true,
            TokenKind::LParen => {
                let at = tokens
                    .prev_significant(current)
                    .and_then(|name| attribute_at(tokens, name));
                if at.is_some() {
                    return Some(if in_braces {
                        Position::Unsupported
                    } else {
                        Position::Expression
                    });
                }
            }
            _ => {}
        }
    }
    None
}

/// Whether `id` is a type expression node.
fn is_type_node(id: AnyNodeId) -> bool {
    id.cast::<PathType>().is_some()
        || id.cast::<LiteralType>().is_some()
        || id.cast::<ParenType>().is_some()
        || id.cast::<FunctionType>().is_some()
        || id.cast::<OptionalType>().is_some()
        || id.cast::<ArrayType>().is_some()
        || id.cast::<UnionType>().is_some()
        || id.cast::<QualifiedPath>().is_some()
}

/// What the marker token's surroundings say the position is.
///
/// Innermost-first: an object literal inside an argument list is a field
/// slot, not an argument slot, because that is the node the cursor is in.
fn classify(spec: &Speculative, token: TokenIdx) -> Position {
    let tokens = spec.tree.tokens();
    if in_prose(spec, token) {
        return Position::Unsupported;
    }
    // A marker inside a type node is a type being written, wherever the
    // expression sits — annotation, signature, bound, `throws`, or a
    // match/catch arm (a type pattern holds a type). The kind rides along
    // on the dotted form: `baml.⎸` in a type slot resolves through the same
    // DotTarget and filters to types. BEFORE the type check: an `@name`
    // sits on the annotated member, and before the dot check: `@stream.⎸`
    // is one attribute name, not a qualified path. An attribute at a
    // position the schema table does not know offers nothing. Its arguments
    // are ordinary ones, classified below.
    let attribute = spec
        .ancestors_of(token)
        .find_map(AnyNodeId::cast::<Attribute>)
        .filter(|&attribute| {
            spec.tree
                .get(attribute)
                .args
                .is_none_or(|args| spec.ancestors_of(token).all(|id| id != AnyNodeId::of(args)))
        });
    if let Some(attribute) = attribute {
        let Some(position) = attribute_position(spec, AnyNodeId::of(attribute)) else {
            return Position::Unsupported;
        };
        return Position::Attribute {
            name_start: tokens.range(spec.tree.get(attribute).at.idx).end(),
            positions: vec![position],
        };
    }
    if let Some(position) = unowned_attribute(spec, token) {
        return position;
    }
    let in_type = spec.ancestors_of(token).any(is_type_node);
    if let Some(dot) = preceding_dot(spec, token) {
        return Position::Dotted {
            dot,
            kind: if in_type {
                PathKind::Type
            } else {
                PathKind::Expr
            },
        };
    }
    if in_type {
        return Position::Type;
    }
    for node in spec.ancestors_of(token) {
        if node.cast::<ObjectLiteral>().is_some() {
            return Position::FieldSlot {
                literal: spec.node_range(node).start(),
            };
        }
        // The VALUE of an already-labelled argument (`tag = <here>`) is an
        // expression; the label is spoken for.
        if let Some(arg) = node.cast::<Arg>()
            && labelled_before(spec, arg, token)
        {
            return Position::Expression;
        }
        if node.cast::<ArgList>().is_some() {
            return Position::ArgumentSlot {
                open_paren: spec.node_range(node).start(),
            };
        }
        // A block, or a template's `${…}` hole and block headers: code.
        if node.cast::<Block>().is_some()
            || node.cast::<TemplateInterp>().is_some()
            || node.cast::<TemplateForOpen>().is_some()
            || node.cast::<TemplateIfOpen>().is_some()
            || node.cast::<TemplateElif>().is_some()
        {
            return Position::Expression;
        }
    }
    if let Some(position) = unowned_attribute_argument(spec, token) {
        return position;
    }
    // Item slots: a bare word the parser could only read as the start of a
    // declaration (top level: a `Bogus` item) or as a field name (class-like
    // bodies — where a declaration keyword is equally writable).
    if tokens.kind(token) == TokenKind::Word
        && let Some(owner) = spec.index.token_owner(token)
    {
        let parent = spec.index.parent(owner);
        let container = if owner.cast::<Bogus>().is_some() {
            parent.and_then(|parent| {
                if parent.cast::<SourceFileNode>().is_some() {
                    Some(ItemContainer::TopLevel)
                } else if parent.cast::<ImplementsFor>().is_some()
                    || parent.cast::<ImplementsBlock>().is_some()
                {
                    Some(ItemContainer::Impl)
                } else {
                    None
                }
            })
        } else if owner.cast::<Name>().is_some()
            && parent.is_some_and(|parent| parent.cast::<Field>().is_some())
        {
            spec.index.ancestors(owner).find_map(|node| {
                if node.cast::<ClassDef>().is_some() {
                    Some(ItemContainer::Class)
                } else if node.cast::<InterfaceDef>().is_some() {
                    Some(ItemContainer::Interface)
                } else {
                    None
                }
            })
        } else {
            None
        };
        if let Some(container) = container {
            return Position::Item { container };
        }
    }
    Position::Unsupported
}

/// The three readings of the `.` at `dot`, tried in resolution's own order.
fn dot_target(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    dot: TextSize,
) -> Option<DotTarget<'_>> {
    if let Some((owner, receiver)) = resolve::receiver_at_dot(db, file, dot) {
        return Some(DotTarget::Value { owner, receiver });
    }
    let chain = qualifier_chain(db, file, dot)?;
    if let Some(definition) = resolve::type_qualifier_at(db, file, &chain) {
        return Some(DotTarget::Type(definition));
    }
    namespace_members_at(db, file, &chain).map(DotTarget::Namespace)
}

/// The dotted prefix the reader has already written, left of `dot` — read
/// from the REAL file (the chain ends before the cursor), never from the
/// fragment being typed.
fn qualifier_chain(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    dot: TextSize,
) -> Option<Vec<baml_base::Name>> {
    let token = syntax::find_token_at_offset(db, file, dot)?;
    let last = token.prev().filter(syntax::TokenRef::is_ident)?;
    Some(syntax::dotted_chain_to(&last))
}

/// Whether this argument already carries its label, i.e. there is an `=`
/// between the argument's start and the cursor.
fn labelled_before(spec: &Speculative, arg: baml_syntax::tree::Id<Arg>, token: TokenIdx) -> bool {
    let tokens = spec.tree.tokens();
    spec.tree
        .get(arg)
        .label
        .is_some_and(|label| tokens.range(label.eq.idx).end() <= tokens.range(token).start())
}

/// Whether the cursor sits in text that is not code: a comment, or the
/// literal part of a string.
///
/// A backtick string is both — its `${…}` interpolations ARE code — so the
/// walk stops at whichever comes first: an interpolation (code, keep going)
/// or the string itself (prose, stop).
fn in_prose(spec: &Speculative, token: TokenIdx) -> bool {
    let kind = spec.tree.tokens().kind(token);
    if matches!(
        kind,
        TokenKind::LineComment
            | TokenKind::BlockComment
            | TokenKind::UnclosedBlockComment
            | TokenKind::DocComment
            | TokenKind::DirectiveComment
            | TokenKind::TemplateChunk
    ) || StringToken::KINDS.contains(kind)
    {
        return true;
    }
    for node in spec.ancestors_of(token) {
        if node.cast::<TemplateInterp>().is_some()
            || node.cast::<TemplateForOpen>().is_some()
            || node.cast::<TemplateIfOpen>().is_some()
            || node.cast::<TemplateElif>().is_some()
        {
            return false;
        }
        if node.cast::<BacktickString>().is_some() {
            return true;
        }
    }
    false
}

/// The `.` immediately before `token` — plain or optional-chaining, since
/// `a?.b` reads a member of `a` exactly as `a.b` does. Trivia between the
/// two is skipped: a dot on its own line is a member access being written
/// across lines, and the receiver is still the value before it.
fn preceding_dot(spec: &Speculative, token: TokenIdx) -> Option<TextSize> {
    let tokens = spec.tree.tokens();
    let previous = tokens.prev_significant(token)?;
    matches!(
        tokens.kind(previous),
        TokenKind::Dot | TokenKind::QuestionDot
    )
    .then(|| tokens.range(previous).start())
}
