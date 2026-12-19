use baml_base::{AttributePosition, SourceFile};
use baml_compiler2_hir::{
    body::BodyOwnerId,
    contributions::Definition,
    resolve::{NamespaceMember, namespace_members_at},
};
use baml_syntax::{
    index::TreeIndex,
    nodes::{
        Arg, ArgList, ArrayType, Attribute, BacktickString, Block, BlockAttr, ClassDef, EnumDef,
        EnumVariant, Field, FileTree, FunctionType, ImplementsBlock, ImplementsFor, InterfaceDef,
        LiteralType, Name, ObjectLiteral, OptionalType, ParenType, PathType, QualifiedPath,
        SourceFile as SourceFileNode, TemplateElif, TemplateForOpen, TemplateIfOpen,
        TemplateInterp, UnionType,
    },
    token::{TokenAtOffset, TokenIdx, TokenKind, TokenSet as _, sets::StringToken},
    tree::{AnyNodeId, Bogus},
};
use text_size::{TextRange, TextSize};

use crate::{resolve, syntax};

const MARKER: &str = "bamlCompletionMarker";

pub(crate) struct CompletionContext<'db> {
    pub(crate) source_range: TextRange,
    pub(crate) analysis: CompletionAnalysis<'db>,
}

pub(crate) enum CompletionAnalysis<'db> {
    Path {
        kind: PathKind,
        qualifier: Option<DotTarget<'db>>,
    },
    CallArgument { call: resolve::CallPosition },
    RecordField {
        literal: resolve::ObjectLiteralPosition<'db>,
    },
    Item { container: ItemContainer },
    Attribute { position: AttributePosition },
    Unsupported,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ItemContainer {
    TopLevel,
    Class,
    Interface,
    Impl,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PathKind {
    Expr,
    Type,
}

pub(crate) enum DotTarget<'db> {
    Value {
        owner: BodyOwnerId<'db>,
        receiver: baml_type::Ty,
    },
    Type(Definition<'db>),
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

        let source_range = if tokens.kind(token) == TokenKind::Word {
            TextRange::new(tokens.range(token).start().min(offset), offset)
        } else {
            TextRange::empty(offset)
        };

        let position = classify(&spec, token);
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
            Position::Attribute { position, .. } => CompletionAnalysis::Attribute { position },
            Position::Unsupported => CompletionAnalysis::Unsupported,
        };

        Some(Self {
            source_range,
            analysis,
        })
    }
}

struct Speculative {
    tree: FileTree,
    index: TreeIndex,
    marker: TextRange,
}

impl Speculative {
    fn node_range(&self, id: AnyNodeId) -> TextRange {
        self.tree.tokens().text_range(self.tree.arenas().span(id))
    }

    fn ancestors_of(&self, token: TokenIdx) -> impl Iterator<Item = AnyNodeId> + '_ {
        self.index
            .token_owner(token)
            .into_iter()
            .flat_map(|owner| self.index.ancestors(owner))
    }
}

fn speculative_parse(text: &str, offset: TextSize) -> Option<Speculative> {
    let at = usize::from(offset);
    if !text.is_char_boundary(at) {
        return None;
    }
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

enum Position {
    Dotted {
        dot: TextSize,
        kind: PathKind,
    },
    Type,
    ArgumentSlot {
        open_paren: TextSize,
    },
    FieldSlot {
        literal: TextSize,
    },
    Item {
        container: ItemContainer,
    },
    Attribute {
        name_start: TextSize,
        position: AttributePosition,
    },
    Expression,
    Unsupported,
}

fn attribute_position(
    spec: &Speculative,
    attribute: AnyNodeId,
    block: bool,
) -> Option<AttributePosition> {
    let mut owners = spec.index.ancestors(attribute).skip(1);
    if block {
        return owners.find_map(|owner| {
            if owner.cast::<ClassDef>().is_some() {
                Some(AttributePosition::Class)
            } else if owner.cast::<EnumDef>().is_some() {
                Some(AttributePosition::Enum)
            } else if owner.cast::<InterfaceDef>().is_some() {
                Some(AttributePosition::Interface)
            } else {
                None
            }
        });
    }
    owners.find_map(|owner| {
        if owner.cast::<Field>().is_some() {
            spec.index.ancestors(owner).skip(1).find_map(|declaration| {
                if declaration.cast::<ClassDef>().is_some() {
                    Some(AttributePosition::ClassField)
                } else if declaration.cast::<InterfaceDef>().is_some() {
                    Some(AttributePosition::InterfaceField)
                } else {
                    None
                }
            })
        } else if owner.cast::<EnumVariant>().is_some() {
            Some(AttributePosition::EnumVariant)
        } else {
            None
        }
    })
}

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

fn classify(spec: &Speculative, token: TokenIdx) -> Position {
    let tokens = spec.tree.tokens();
    if in_prose(spec, token) {
        return Position::Unsupported;
    }
    let attribute = spec.ancestors_of(token).find_map(|id| {
        if id.cast::<Attribute>().is_some() {
            Some((id, false))
        } else if id.cast::<BlockAttr>().is_some() {
            Some((id, true))
        } else {
            None
        }
    });
    if let Some((attribute, block)) = attribute {
        let Some(position) = attribute_position(spec, attribute, block) else {
            return Position::Unsupported;
        };
        let range = spec.node_range(attribute);
        let ats = spec.tree.text()[range]
            .bytes()
            .take_while(|b| *b == b'@')
            .count();
        return Position::Attribute {
            name_start: range.start() + TextSize::from(u32::try_from(ats).unwrap_or(u32::MAX)),
            position,
        };
    }
    if tokens
        .prev_significant(token)
        .is_some_and(|previous| matches!(tokens.kind(previous), TokenKind::At | TokenKind::AtAt))
    {
        return Position::Unsupported;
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
        if node.cast::<Block>().is_some()
            || node.cast::<TemplateInterp>().is_some()
            || node.cast::<TemplateForOpen>().is_some()
            || node.cast::<TemplateIfOpen>().is_some()
            || node.cast::<TemplateElif>().is_some()
        {
            return Position::Expression;
        }
    }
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

fn qualifier_chain(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    dot: TextSize,
) -> Option<Vec<baml_base::Name>> {
    let token = syntax::find_token_at_offset(db, file, dot)?;
    let last = token.prev().filter(syntax::TokenRef::is_ident)?;
    Some(syntax::dotted_chain_to(&last))
}

fn labelled_before(spec: &Speculative, arg: baml_syntax::tree::Id<Arg>, token: TokenIdx) -> bool {
    let tokens = spec.tree.tokens();
    spec.tree
        .get(arg)
        .label
        .is_some_and(|label| tokens.range(label.eq.idx).end() <= tokens.range(token).start())
}

fn in_prose(spec: &Speculative, token: TokenIdx) -> bool {
    let kind = spec.tree.tokens().kind(token);
    if matches!(
        kind,
        TokenKind::LineComment
            | TokenKind::BlockComment
            | TokenKind::UnclosedBlockComment
            | TokenKind::DocComment
            | TokenKind::DirectiveComment
            | TokenKind::HeaderComment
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

fn preceding_dot(spec: &Speculative, token: TokenIdx) -> Option<TextSize> {
    let tokens = spec.tree.tokens();
    let previous = tokens.prev_significant(token)?;
    matches!(
        tokens.kind(previous),
        TokenKind::Dot | TokenKind::QuestionDot
    )
    .then(|| tokens.range(previous).start())
}
