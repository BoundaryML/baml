use baml_syntax::{
    Token,
    nodes::{
        AnyClassMember, AnyDoc, AnyEnumMember, AnyFunctionBody, AnyImplMember, AnyInterfaceMember,
        AnyItem, AnyType, ArgList, AssocBound, AssocDefault, AssocTypeDecl, AssocTypeDef,
        Attribute, BindingIntroducer, BoundArm, ClassDef, DefaultValue, Directive, DirectiveKind,
        DocLine, DottedName, EnumDef, EnumVariant, Field, FunctionDef, GenericParam,
        GenericParamBounds, GenericParamList, GlobalDef, ImplementsBlock, ImplementsFor,
        InterfaceDef, InterfaceFieldLink, LendsClause, LetItem, MacroAttribute, MethodSig, Name,
        Param, ParamList, PathSegment, RequiresClause, ReturnType, SourceFile, StringLit, TestDef,
        ThrowsClause, TypeAliasDef, TypeAscription, TypeBindingStmt,
    },
    token::{
        Ident, KindSet, TokenIdx, TokenKind, TokenSet, ctx, doc, kw, punct,
        sets::{
            FunctionModifier, ImplementsKw, MemberSep, NameToken, ParamOwnershipKw, StringToken,
            TestKw,
        },
    },
    tree::{AnyNodeId, Bogus, Id, List, Missing, TokenRange},
};

use crate::{
    cursor::{Cursor, Mark},
    error::ParseError,
    expr::{EXPR_NAME, Restrictions, at_expression_start, expr, with_clause},
    lookahead::{at_binding_intro, at_global_def, at_implements_head},
    parser::{Parse, Parser},
    stmts::{Semi, at_let_type, block, body_block, eat_binding_introducer, let_stmt},
    types::{
        MEMBER_NAME, TypeOpts, any_type, any_type_with, eat_lends, eat_throws, is_at_type_start,
        reject_unmatched_greater,
    },
};

pub(crate) const TOP_LEVEL_KEYWORD: KindSet = KindSet::new(&[
    TokenKind::Class,
    TokenKind::Enum,
    TokenKind::Interface,
    TokenKind::Function,
    TokenKind::Implements,
    TokenKind::Implement,
    TokenKind::Test,
    TokenKind::Testset,
]);

/// Whether the cursor is at a [`TOP_LEVEL_KEYWORD`] that is not a name here.
fn at_top_level_keyword(cur: Cursor<'_>) -> bool {
    cur.at_set(TOP_LEVEL_KEYWORD) && (!cur.at(TokenKind::Implements) || at_implements_head(cur))
}

/// Reserved words of the interface syntax remain valid method and field-link
/// names — notably on the reflection types.
const FUNCTION_NAME: KindSet = Ident::KINDS.union(KindSet::new(&[
    TokenKind::Implement,
    TokenKind::Extends,
    TokenKind::Requires,
    TokenKind::Interface,
]));
const _: () = assert!(FUNCTION_NAME.is_subset(NameToken::KINDS));

/// Whether the cursor is at the head of an item no body can nest — `class
/// Name {`, `function name(`, … — so a body still open here was
/// never closed. Reserved words are also member names (`class Class` is a
/// field), hence the whole head shape. `implements` blocks live in class
/// bodies and tests nest in testsets; neither is a head.
pub(crate) fn at_item_head(cur: Cursor<'_>) -> bool {
    const TYPE_OPENER: KindSet = KindSet::new(&[TokenKind::LBrace, TokenKind::Less]);
    const FUNCTION_OPENER: KindSet = KindSet::new(&[TokenKind::LParen, TokenKind::Less]);
    if cur.at(TokenKind::Inline) && cur.nth_is(1, TokenKind::Function) {
        return cur.kind(2).is_some_and(|kind| FUNCTION_NAME.contains(kind))
            && cur
                .kind(3)
                .is_some_and(|kind| FUNCTION_OPENER.contains(kind));
    }
    let (name, opener) = match cur.kind(0) {
        Some(TokenKind::Class | TokenKind::Enum | TokenKind::Interface) => {
            (Ident::KINDS, TYPE_OPENER)
        }
        Some(TokenKind::Function) => (FUNCTION_NAME, FUNCTION_OPENER),
        _ => return false,
    };
    cur.kind(1).is_some_and(|kind| name.contains(kind))
        && cur.kind(2).is_some_and(|kind| opener.contains(kind))
}

fn at_item_start(cur: Cursor<'_>) -> bool {
    const ITEM_START: KindSet = TOP_LEVEL_KEYWORD.union(KindSet::new(&[
        TokenKind::Type,
        TokenKind::DocComment,
        TokenKind::DirectiveComment,
    ]));
    cur.at_set(ITEM_START)
        || at_macro_attribute(cur)
        || at_macro_function(cur)
        || (cur.at(TokenKind::At) && cur.has_newline_ahead())
        || at_global_def(cur)
        || at_binding_intro(cur)
        || at_inline_function(cur)
        || at_function_modifier(cur)
        || at_rust_class(cur)
        || at_default_implements(cur)
}

/// At `macro function`: `macro` is an ordinary identifier everywhere else.
fn at_macro_function(cur: Cursor<'_>) -> bool {
    cur.at(TokenKind::Macro) && cur.nth_is(1, TokenKind::Function)
}

/// At the `#[` of a macro attribute, with nothing between the two.
pub(crate) fn at_macro_attribute(cur: Cursor<'_>) -> bool {
    cur.at(TokenKind::Hash)
        && cur.nth_is(1, TokenKind::LBracket)
        && cur.nth(0).map(|idx| idx.0 + 1) == cur.nth(1).map(|idx| idx.0)
}

/// At `inline function`, `inline rust ["<crate>"] function`, or `inline builtin function`:
/// `inline` is an ordinary identifier everywhere else.
fn at_inline_function(cur: Cursor<'_>) -> bool {
    if !cur.at(TokenKind::Inline) {
        return false;
    }
    cur.nth_is(1, TokenKind::Function)
        || (cur.nth_is(1, TokenKind::Rust)
            && (cur.nth_is(2, TokenKind::Function)
                || (cur.nth_is(2, TokenKind::String) && cur.nth_is(3, TokenKind::Function))))
        || (cur.nth_is(1, TokenKind::Builtin) && cur.nth_is(2, TokenKind::Function))
}

/// At a field named `implements`. It needs its colon: `implements T` is a block
/// that lacks its braces.
fn at_implements_field(cur: Cursor<'_>) -> bool {
    cur.at(TokenKind::Implements) && cur.nth_is(1, TokenKind::Colon)
}

/// At `default implements` or `default implement`: `default` is a name anywhere else.
fn at_default_implements(cur: Cursor<'_>) -> bool {
    cur.at(TokenKind::Default)
        && (cur.nth_is(1, TokenKind::Implements) || cur.nth_is(1, TokenKind::Implement))
}

fn at_function_modifier(cur: Cursor<'_>) -> bool {
    if cur.at(TokenKind::Rust) {
        cur.nth_is(1, TokenKind::Function)
            || (cur.nth_is(1, TokenKind::String) && cur.nth_is(2, TokenKind::Function))
    } else {
        cur.at(TokenKind::Builtin) && cur.nth_is(1, TokenKind::Function)
    }
}

fn at_rust_class(cur: Cursor<'_>) -> bool {
    cur.at(TokenKind::Rust)
        && (cur.nth_is(1, TokenKind::Class)
            || (cur.nth_is(1, TokenKind::String) && cur.nth_is(2, TokenKind::Class)))
}

#[derive(Default)]
struct FunctionPrefixes {
    macro_kw: Option<Token!["macro"]>,
    inline_kw: Option<Token!["inline"]>,
    modifier: Option<Token![FunctionModifier]>,
    rust_crate: Option<Id<StringLit>>,
}

fn eat_function_prefixes(p: &mut Parser<'_, '_>) -> FunctionPrefixes {
    if at_macro_function(p.cur) {
        return FunctionPrefixes {
            macro_kw: p.cur.eat::<ctx::Macro>(),
            ..FunctionPrefixes::default()
        };
    }
    let inline_kw = if at_inline_function(p.cur) {
        p.cur.eat::<ctx::Inline>()
    } else {
        None
    };
    let (modifier, rust_crate) = eat_function_modifier(p);
    FunctionPrefixes {
        macro_kw: None,
        inline_kw,
        modifier,
        rust_crate,
    }
}

fn eat_function_modifier(
    p: &mut Parser<'_, '_>,
) -> (Option<Token![FunctionModifier]>, Option<Id<StringLit>>) {
    if !at_function_modifier(p.cur) {
        return (None, None);
    }
    let modifier = p.cur.eat_in::<FunctionModifier>();
    let rust_crate = if modifier.is_some() && p.cur.at(TokenKind::String) {
        string_lit(p, StringSite::Literal)
    } else {
        None
    };
    (modifier, rust_crate)
}

fn eat_rust_class(p: &mut Parser<'_, '_>) -> (Option<Token!["rust"]>, Option<Id<StringLit>>) {
    if !at_rust_class(p.cur) {
        return (None, None);
    }
    let rust = p.cur.eat::<ctx::Rust>();
    let rust_crate = if rust.is_some() && p.cur.at(TokenKind::String) {
        string_lit(p, StringSite::Literal)
    } else {
        None
    };
    (rust, rust_crate)
}

const SIGNATURE_RESUME: KindSet = KindSet::new(&[
    TokenKind::LParen,
    TokenKind::Less,
    TokenKind::LBrace,
    TokenKind::Arrow,
    TokenKind::FatArrow,
]);

const INVALID_ALIAS_END: KindSet = KindSet::new(&[
    TokenKind::LBrace,
    TokenKind::RBrace,
    TokenKind::Class,
    TokenKind::Enum,
    TokenKind::Function,
    TokenKind::Test,
]);

fn expect_name(p: &mut Parser<'_, '_>, expected: &str) -> Result<Id<Name>, Missing> {
    p.expect_name(Ident::KINDS, expected)
}

pub(crate) fn eat_parameter_name(p: &mut Parser<'_, '_>) -> Option<Id<Name>> {
    if p.cur.text_at(0) == Some("$trace") {
        p.error_here(
            "`$trace` is reserved for invocation tracing and cannot be declared as a parameter",
        );
        return p.eat_dollar_name();
    }
    p.eat_name(EXPR_NAME)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StringSite {
    Expr,
    Literal,
}

impl StringSite {
    fn raw_string_fix(self) -> RawStringFix {
        match self {
            StringSite::Expr => RawStringFix::Offered,
            StringSite::Literal => RawStringFix::Unavailable,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RawStringFix {
    Offered,
    Unavailable,
}

pub(crate) fn string_token_diagnostics(p: &mut Parser<'_, '_>, idx: TokenIdx, site: StringSite) {
    match p.cur.tokens().kind(idx) {
        TokenKind::UnclosedString => p.unexpected("Unclosed string literal"),
        TokenKind::UnclosedRawString => p.unexpected("Unclosed raw string literal"),
        TokenKind::UnclosedByteString => p.unexpected("Unclosed byte string literal"),
        TokenKind::String | TokenKind::ByteString => {
            report_escape_issues(p, idx, site.raw_string_fix());
        }
        TokenKind::RawString => {}
        other => unreachable!("not a string token: {other:?}"),
    }
}

/// Report every escape sequence in the body of the closed `"…"` or `b"…"`
/// literal at `idx` that does not decode — once, here, however many readers
/// decode the literal later (they keep such sequences verbatim). An unclosed
/// literal is not checked: its missing closer is its diagnostic.
fn report_escape_issues(p: &mut Parser<'_, '_>, idx: TokenIdx, fix: RawStringFix) {
    use baml_base::escape::{byte_string_literal_escape_issues, string_literal_escape_issues};
    let text = p.cur.text_of(idx);
    debug_assert!(
        text.len() >= 2 && text.ends_with('"'),
        "a closed literal: {text:?}"
    );
    let (opener, issues) = match p.cur.tokens().kind(idx) {
        TokenKind::String => (1, string_literal_escape_issues(&text[1..text.len() - 1])),
        TokenKind::ByteString => (
            2,
            byte_string_literal_escape_issues(&text[2..text.len() - 1]),
        ),
        other => unreachable!("not an escaped string token: {other:?}"),
    };
    let body_start = p.cur.token_range(idx).start() + text_size::TextSize::from(opener);
    report_escape_issues_from(p, body_start, issues, fix);
}

pub(crate) fn report_escape_issues_from(
    p: &mut Parser<'_, '_>,
    body_start: text_size::TextSize,
    issues: Vec<baml_base::escape::EscapeIssue>,
    fix: RawStringFix,
) {
    let offset = |n: usize| {
        text_size::TextSize::try_from(n)
            .unwrap_or_else(|_| unreachable!("an offset inside a lexed token fits in u32"))
    };
    for mut issue in issues {
        if fix == RawStringFix::Unavailable {
            issue.suggest_raw_string = false;
        }
        let start = body_start + offset(issue.start);
        let range = text_size::TextRange::new(start, start + offset(issue.len));
        p.out
            .report(ParseError::InvalidStringEscape { issue, range });
    }
}

pub(crate) fn string_lit(p: &mut Parser<'_, '_>, site: StringSite) -> Option<Id<StringLit>> {
    let token = p.cur.eat_in::<StringToken>()?;
    string_token_diagnostics(p, token.idx, site);
    Some(p.alloc(Mark::of(token), StringLit { token }))
}

impl Parse for Attribute {
    type Head = Token!["@"];
    fn parse(p: &mut Parser<'_, '_>, at: Self::Head) -> Id<Self> {
        let mark = Mark::of(at);
        if p.cur.has_newline_ahead() {
            let range = p.cur.token_range(at.idx);
            let path = Err(p.missing_because("attribute is missing a name", range));
            return p.alloc(
                mark,
                Attribute {
                    at,
                    path,
                    args: None,
                },
            );
        }
        let path = attr_path(p, "attribute name", "attribute name segment after dot");
        let args = attr_args(p, path.is_ok());
        p.alloc(mark, Attribute { at, path, args })
    }
}

/// `#[name.segment(args)]`, with the cursor [`at_macro_attribute`].
fn macro_attribute(p: &mut Parser<'_, '_>) -> Id<MacroAttribute> {
    let (Some(hash), Some(l)) = (p.cur.eat::<punct::Hash>(), p.cur.eat::<punct::LBracket>()) else {
        unreachable!("a macro attribute starts with `#[`")
    };
    let path = attr_path(p, "macro name", "macro name segment after dot");
    let args = attr_args(p, path.is_ok());
    let mut r = p.expect::<punct::RBracket>();
    if r.is_err() {
        // The rest of the line can hold it: `#[a b]`.
        let mut rest = p.cur;
        while !rest.at_end() && !rest.at(TokenKind::RBracket) && !rest.has_newline_ahead() {
            rest.skip();
        }
        if !rest.has_newline_ahead()
            && let Some(found) = rest.eat::<punct::RBracket>()
        {
            p.cur = rest;
            r = Ok(found);
        }
    }
    p.alloc(
        Mark::of(hash),
        MacroAttribute {
            hash,
            l,
            path,
            args,
            r,
        },
    )
}

/// The `name.segment` of an attribute.
fn attr_path(
    p: &mut Parser<'_, '_>,
    name: &'static str,
    segment: &'static str,
) -> Result<Id<DottedName>, Missing> {
    match p.cur.eat_set::<NameToken>(Ident::KINDS) {
        Some(head) => Ok(dotted_name(p, head, Ident::KINDS, segment)),
        None => Err(p.missing(name)),
    }
}

/// The `(args)` of an attribute whose name is there, parsed with normal call arguments.
fn attr_args(p: &mut Parser<'_, '_>, named: bool) -> Option<Id<ArgList>> {
    if !named {
        return None;
    }
    p.cur.eat::<punct::LParen>().map(|l| ArgList::parse(p, l))
}

fn skip_attribute(p: &mut Parser<'_, '_>) {
    p.probe(|p| {
        if let Some(at) = p.cur.eat::<punct::At>() {
            Attribute::parse(p, at);
        }
    });
}

/// Report the attributes on the line of the declaration that was just parsed,
/// up to where its separator would be. An attribute precedes what it
/// annotates; read as the next declaration's, one written after its own would
/// silently move there. The tokens stay unowned.
fn reject_trailing_attributes(p: &mut Parser<'_, '_>) {
    let last = TokenIdx(p.cur.end().0 - 1);
    if p.cur.tokens().kind(last) == TokenKind::Semicolon {
        return;
    }
    let mark = p.cur.mark();
    while p.cur.at(TokenKind::At) && !p.cur.has_newline_ahead() {
        skip_attribute(p);
    }
    let tokens = p.cur.range_from(mark);
    if !tokens.is_empty() {
        let range = p.cur.text_range(tokens);
        p.error(
            "attributes are written before the declaration they annotate: move this one in front of it, or, if it belongs to the next declaration, start a new line",
            range,
        );
    }
}

/// A `///` or `//baml:` line or an attribute read before a declaration, not yet
/// a node: it becomes one once the declaration that owns it is known, or one `Bogus`
/// with its neighbours when no declaration follows — so no node is ever
/// allocated and then left unreferenced.
pub(crate) enum DocPart {
    Doc(Token![DocComment]),
    Directive(Token![DocToken], DirectiveKind),
    Invalid(Token![DocToken], DocProblem),
    Attribute(TokenRange),
    /// `#[name(args)]`, likewise.
    Macro(TokenRange),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DocProblem {
    UnknownDirective,
    /// `baml:$trace` with no `=a.b.c` hook path after it.
    MalformedTraceHook,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum DocOwner<'a> {
    /// A function definition, named once its name has parsed: attributes and
    /// directives, with one trace hook at most.
    Function {
        name: Option<&'a str>,
    },
    Interface,
    Data,
    Other,
}

const TRACE_HOOK_MISPLACED: &str = "Trace hooks can only be attached to function definitions.\nhelp: Place `/// baml:$trace=...` immediately before a function definition.";
const TRACE_PASSTHROUGH_MISPLACED: &str =
    "The internal trace_passthrough directive must immediately precede a function definition.";
const TRACE_HOOK_MALFORMED: &str = "Expected `/// baml:$trace=hook_name` with a function reference.\nhelp: Use a function name without call parentheses, for example `/// baml:$trace=trace.empty_span`.";

impl DocPart {
    fn tokens(&self) -> TokenRange {
        let token = match self {
            DocPart::Doc(token) => token.idx,
            DocPart::Directive(token, _) | DocPart::Invalid(token, _) => token.idx,
            DocPart::Attribute(tokens) | DocPart::Macro(tokens) => return *tokens,
        };
        TokenRange::new(token, TokenIdx(token.0 + 1))
    }
}

fn leading_docs(p: &mut Parser<'_, '_>) -> Vec<DocPart> {
    let mut parts = Vec::new();
    loop {
        if let Some(token) = p.cur.eat::<doc::DocComment>() {
            parts.push(doc_line(p, token));
        } else if let Some(token) = p.cur.eat::<doc::DirectiveComment>() {
            parts.push(directive(p, token));
        } else if p.cur.at(TokenKind::At) {
            let mark = p.cur.mark();
            skip_attribute(p);
            parts.push(DocPart::Attribute(p.cur.range_from(mark)));
        } else if at_macro_attribute(p.cur) {
            let mark = p.cur.mark();
            p.probe(macro_attribute);
            parts.push(DocPart::Macro(p.cur.range_from(mark)));
        } else {
            return parts;
        }
    }
}

/// A `///` line after its token: a doc line, unless it is a `baml:$trace`
/// hook.
fn doc_line(p: &Parser<'_, '_>, token: Token![DocComment]) -> DocPart {
    let text = p.cur.text_of(token.idx);
    match DirectiveKind::trace_hook_value(text) {
        Some(value) => trace_hook(token.widen(), value),
        None => DocPart::Doc(token),
    }
}

/// A `//baml:` line after its token: the directive it names, or invalid when
/// it names none. `//baml:$trace=…` is the hook too.
fn directive(p: &Parser<'_, '_>, token: Token![DirectiveComment]) -> DocPart {
    let text = p.cur.text_of(token.idx);
    if let Some(value) = DirectiveKind::trace_hook_value(text) {
        return trace_hook(token.widen(), value);
    }
    match DirectiveKind::of_comment(text) {
        Some(kind) => DocPart::Directive(token.widen(), kind),
        None => DocPart::Invalid(token.widen(), DocProblem::UnknownDirective),
    }
}

/// `baml:$trace` with `value` after it: the hook when the value is `=a.b.c`.
fn trace_hook(token: Token![DocToken], value: &str) -> DocPart {
    if DirectiveKind::trace_hook_path(value).is_some() {
        return DocPart::Directive(token, DirectiveKind::Trace);
    }
    DocPart::Invalid(token, DocProblem::MalformedTraceHook)
}

fn alloc_docs(p: &mut Parser<'_, '_>, docs: Vec<DocPart>, owner: DocOwner<'_>) -> Vec<AnyDoc> {
    let mut hook_seen = false;
    docs.into_iter()
        .map(|part| {
            if let DocPart::Attribute(tokens) = part {
                return AnyDoc::Attribute(alloc_attribute(p, tokens, owner));
            }
            if let DocPart::Macro(tokens) = part {
                return AnyDoc::Macro(read_again(p, tokens, macro_attribute));
            }
            // The declaration's keyword has been read by now: each node
            // spans exactly its own line.
            let (token, end) = (part.tokens().start(), part.tokens().end());
            let text = p.cur.text_of(token).trim_end();
            let message = match owner {
                DocOwner::Function { name } => match part {
                    DocPart::Attribute(_) | DocPart::Macro(_) => unreachable!("returned above"),
                    DocPart::Doc(token) => {
                        return AnyDoc::Doc(p.alloc_to(Mark::of(token), end, DocLine { token }));
                    }
                    DocPart::Directive(_, DirectiveKind::Trace) if hook_seen => format!(
                        "Function `{}` declares more than one trace hook.\nhelp: Keep one `/// baml:$trace=...` directive.",
                        name.unwrap_or_default()
                    ),
                    DocPart::Directive(_, DirectiveKind::InClassOnly) => {
                        format!("`{text}` can only be attached to interface definitions.")
                    }
                    DocPart::Directive(token, kind) => {
                        hook_seen |= kind == DirectiveKind::Trace;
                        return AnyDoc::Directive(p.alloc_to(
                            Mark::of(token),
                            end,
                            Directive { token, kind },
                        ));
                    }
                    DocPart::Invalid(_, DocProblem::UnknownDirective) => {
                        format!("unknown directive `{text}`")
                    }
                    DocPart::Invalid(_, DocProblem::MalformedTraceHook) => match name {
                        Some(name) => format!(
                            "Invalid trace hook directive on function `{name}`.\n{TRACE_HOOK_MALFORMED}"
                        ),
                        None => format!("Invalid trace hook directive. {TRACE_HOOK_MALFORMED}"),
                    },
                },
                DocOwner::Interface => match part {
                    DocPart::Attribute(_) | DocPart::Macro(_) => unreachable!("returned above"),
                    DocPart::Doc(token) => {
                        return AnyDoc::Doc(p.alloc_to(Mark::of(token), end, DocLine { token }));
                    }
                    DocPart::Directive(token, kind @ DirectiveKind::InClassOnly) => {
                        return AnyDoc::Directive(p.alloc_to(
                            Mark::of(token),
                            end,
                            Directive { token, kind },
                        ));
                    }
                    DocPart::Directive(_, DirectiveKind::Trace)
                    | DocPart::Invalid(_, DocProblem::MalformedTraceHook) => {
                        TRACE_HOOK_MISPLACED.to_string()
                    }
                    DocPart::Directive(_, DirectiveKind::TracePassthrough) => {
                        TRACE_PASSTHROUGH_MISPLACED.to_string()
                    }
                    DocPart::Directive(
                        _,
                        DirectiveKind::TaggedString
                        | DirectiveKind::TrustMeBro
                        | DirectiveKind::TrustMeBroSuspend
                        | DirectiveKind::Internal,
                    ) => format!("`{text}` can only be attached to function definitions."),
                    DocPart::Directive(_, DirectiveKind::RustAsync | DirectiveKind::RustObjectWrites) => {
                        format!("`{text}` can only be attached to a `rust function`.")
                    }
                    DocPart::Invalid(_, DocProblem::UnknownDirective) => {
                        format!("unknown directive `{text}`")
                    }
                },
                DocOwner::Data | DocOwner::Other => match part {
                    DocPart::Attribute(_) | DocPart::Macro(_) => unreachable!("returned above"),
                    DocPart::Doc(token) => {
                        return AnyDoc::Doc(p.alloc_to(Mark::of(token), end, DocLine { token }));
                    }
                    DocPart::Directive(_, DirectiveKind::InClassOnly) => {
                        format!("`{text}` can only be attached to interface definitions.")
                    }
                    DocPart::Directive(_, DirectiveKind::Trace)
                    | DocPart::Invalid(_, DocProblem::MalformedTraceHook) => {
                        TRACE_HOOK_MISPLACED.to_string()
                    }
                    DocPart::Directive(_, DirectiveKind::TracePassthrough) => {
                        TRACE_PASSTHROUGH_MISPLACED.to_string()
                    }
                    DocPart::Directive(
                        _,
                        DirectiveKind::TaggedString
                        | DirectiveKind::TrustMeBro
                        | DirectiveKind::TrustMeBroSuspend
                        | DirectiveKind::Internal,
                    ) => format!("`{text}` can only be attached to function definitions."),
                    DocPart::Directive(_, DirectiveKind::RustAsync | DirectiveKind::RustObjectWrites) => {
                        format!("`{text}` can only be attached to a `rust function`.")
                    }
                    DocPart::Invalid(_, DocProblem::UnknownDirective) => {
                        format!("unknown directive `{text}`")
                    }
                },
            };
            let range = p.cur.token_range(token);
            let error = ParseError::InvalidDirective { message, range };
            AnyDoc::Bogus(p.bogus_tokens(TokenRange::new(token, end), error))
        })
        .collect()
}

fn alloc_attribute(
    p: &mut Parser<'_, '_>,
    tokens: TokenRange,
    owner: DocOwner<'_>,
) -> Id<Attribute> {
    match owner {
        DocOwner::Function { .. } | DocOwner::Interface | DocOwner::Data => {}
        DocOwner::Other => {
            let range = p.cur.text_range(tokens);
            p.error(
                "attributes can only be attached to functions, classes, enums, class fields and enum variants",
                range,
            );
        }
    }
    read_again(p, tokens, |p| {
        let at = p
            .cur
            .eat::<punct::At>()
            .unwrap_or_else(|| unreachable!("an attribute was read at its `@`"));
        Attribute::parse(p, at)
    })
}

/// What `read` makes of `tokens`, which the cursor has passed.
fn read_again<T>(
    p: &mut Parser<'_, '_>,
    tokens: TokenRange,
    read: impl FnOnce(&mut Parser<'_, '_>) -> T,
) -> T {
    let after = p.cur;
    p.cur.set_pos(after.sig_index(tokens.start()));
    let node = read(p);
    p.cur = after;
    node
}

fn reject_docs(p: &mut Parser<'_, '_>, docs: &[DocPart]) -> Option<Id<Bogus>> {
    let tokens = TokenRange::new(docs.first()?.tokens().start(), docs.last()?.tokens().end());
    let range = p.cur.text_range(tokens);
    let error = if docs.iter().any(|doc| matches!(doc, DocPart::Macro(_))) {
        ParseError::InvalidSyntax {
            message: "a `#[macro]` must directly precede the declaration it changes".to_string(),
            range,
        }
    } else if docs.iter().any(|doc| matches!(doc, DocPart::Attribute(_))) {
        ParseError::InvalidSyntax {
            message:
                "attributes must directly precede the function, class, enum, field or variant they annotate"
                    .to_string(),
            range,
        }
    } else {
        ParseError::InvalidDirective {
            message: "`///` doc comments and `//baml:` directives must directly precede the declaration they belong to; use `//` for a plain comment".to_string(),
            range,
        }
    };
    Some(p.bogus_tokens(tokens, error))
}

fn prefixed_mark<S: TokenSet>(docs: &[DocPart], token: baml_syntax::token::Token<S>) -> Mark {
    docs.first()
        .map_or(Mark::of(token), |doc| Mark::at(doc.tokens().start()))
}

pub(crate) fn dotted_name(
    p: &mut Parser<'_, '_>,
    head: Token![NameToken],
    segment: KindSet,
    expected: &str,
) -> Id<DottedName> {
    let mark = Mark::of(head);
    let head = p.name(head);
    let segments = path_segments(p, |p| p.expect_name(segment, expected));
    let segments = p.out.alloc_list(segments);
    p.alloc(mark, DottedName { head, segments })
}

pub(crate) fn path_segments(
    p: &mut Parser<'_, '_>,
    mut segment: impl FnMut(&mut Parser<'_, '_>) -> Result<Id<Name>, Missing>,
) -> Vec<PathSegment> {
    let mut segments = Vec::new();
    while let Some(dot) = p.cur.eat::<punct::Dot>() {
        let name = segment(p);
        let ended = name.is_err();
        segments.push(PathSegment { dot, name });
        if ended {
            break;
        }
    }
    segments
}

impl Parse for GenericParamList {
    type Head = Token!["<"];
    fn parse(p: &mut Parser<'_, '_>, l: Self::Head) -> Id<Self> {
        let params = p.sep_list(TokenKind::Greater, |p| generic_param(p));
        let r = p.expect::<punct::Greater>();
        p.alloc(Mark::of(l), GenericParamList { l, params, r })
    }
}

fn generic_param(p: &mut Parser<'_, '_>) -> Option<Id<GenericParam>> {
    let Some(name) = p.eat_name(Ident::KINDS) else {
        p.unexpected("type parameter name");
        return None;
    };
    let bounds = p
        .cur
        .eat::<kw::Extends>()
        .map(|kw| GenericParamBounds::parse(p, kw));
    let mark = p.mark_of(AnyNodeId::of(name));
    Some(p.alloc(mark, GenericParam { name, bounds }))
}

impl Parse for GenericParamBounds {
    type Head = Token!["extends"];
    fn parse(p: &mut Parser<'_, '_>, kw: Self::Head) -> Id<Self> {
        let mark = Mark::of(kw);
        let first = any_type(p);
        let mut rest = Vec::new();
        while let Some(and) = p.cur.eat::<punct::And>() {
            let ty = any_type(p);
            let ended = ty.is_err();
            rest.push(BoundArm { and, ty });
            if ended {
                break;
            }
        }
        let rest = p.out.alloc_list(rest);
        if p.cur.at(TokenKind::As) {
            p.error_here("generic bound aliases are not supported; use `.upcast<Interface<...>>()` at call sites");
            p.cur.skip();
            if p.cur.at_ident() {
                p.cur.skip();
            } else {
                p.unexpected("alias name");
            }
        }
        p.alloc(mark, GenericParamBounds { kw, first, rest })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Annotation {
    Required,
    Optional,
}

impl Parse for ParamList {
    type Head = Token!["("];
    fn parse(p: &mut Parser<'_, '_>, l: Self::Head) -> Id<Self> {
        param_list(p, l, Annotation::Required)
    }
}

pub(crate) fn param_list(
    p: &mut Parser<'_, '_>,
    l: Token!["("],
    annotation: Annotation,
) -> Id<ParamList> {
    let params = p.sep_list(TokenKind::RParen, |p| param(p, annotation));
    let r = p.expect::<punct::RParen>();
    p.alloc(Mark::of(l), ParamList { l, params, r })
}

fn param(p: &mut Parser<'_, '_>, annotation: Annotation) -> Option<Id<Param>> {
    let mark = p.cur.mark();
    let modifier = if p.cur.at_in::<ParamOwnershipKw>()
        && p.cur.kind(1).is_some_and(|k| EXPR_NAME.contains(k))
    {
        p.cur.eat_in::<ParamOwnershipKw>()
    } else {
        None
    };
    let is_self = p.cur.at(TokenKind::SelfValue);
    let Some(name) = eat_parameter_name(p) else {
        p.unexpected("parameter name");
        return None;
    };
    let ascription = if is_self {
        None
    } else {
        let ascription_mark = p.cur.mark();
        (annotation == Annotation::Required || p.cur.at(TokenKind::Colon)).then(|| {
            let (colon, ty) = colon_type(p);
            p.alloc(ascription_mark, TypeAscription { colon, ty })
        })
    };
    // `self` consumes a default too, so lowering can reject it specifically.
    let default = p.cur.eat::<punct::Equals>().map(|eq| {
        let value = if at_expression_start(p.cur) {
            expr(p, Restrictions::empty())
        } else {
            Err(p.missing("expression"))
        };
        p.alloc(Mark::of(eq), DefaultValue { eq, value })
    });
    Some(p.alloc(
        mark,
        Param {
            modifier,
            name,
            ascription,
            default,
        },
    ))
}

fn colon_type(p: &mut Parser<'_, '_>) -> (Result<Token![":"], Missing>, Result<AnyType, Missing>) {
    let colon = p.expect::<punct::Colon>();
    let ty = colon.and_then(|_| any_type(p));
    reject_unmatched_greater(p);
    (colon, ty)
}

/// The head every function-shaped member shares:
/// `function name<G>(params) -> R throws E`. Its docs are not here: what
/// they may hold depends on whether a body follows, so the caller owns them
/// once it knows.
struct Signature {
    kw: Token!["function"],
    name: Result<Id<Name>, Missing>,
    generics: Option<Id<GenericParamList>>,
    params: Result<Id<ParamList>, Missing>,
    ret: Result<Id<ReturnType>, Missing>,
    lends: Option<Id<LendsClause>>,
    throws: Option<Id<ThrowsClause>>,
}

impl Signature {
    fn function_docs(&self, p: &mut Parser<'_, '_>, docs: Vec<DocPart>) -> List<AnyDoc> {
        let name = self
            .name
            .ok()
            .map(|id| p.cur.text_of(p.out.get(id).token.idx));
        let docs = alloc_docs(p, docs, DocOwner::Function { name });
        p.out.alloc_list(docs)
    }
}

fn signature(p: &mut Parser<'_, '_>, kw: Token!["function"]) -> Signature {
    let name = match p.eat_name(FUNCTION_NAME) {
        Some(name) => Ok(name),
        None => {
            let missing = p.missing("function name");
            p.cur.skip_until(SIGNATURE_RESUME);
            Err(missing)
        }
    };

    let generics = p
        .cur
        .eat::<punct::Less>()
        .map(|l| GenericParamList::parse(p, l));

    let params = match p.cur.eat::<punct::LParen>() {
        Some(l) => Ok(ParamList::parse(p, l)),
        None => Err(p.missing("'('")),
    };

    // `=>` is accepted in place of `->`; the formatter canonicalizes.
    let ret = if let Some(arrow) = p.cur.eat_in::<baml_syntax::token::sets::AnyArrow>() {
        let ty = any_type_with(p, TypeOpts::NO_LENDS);
        reject_unmatched_greater(p);
        Ok(p.alloc(Mark::of(arrow), ReturnType { arrow, ty }))
    } else {
        Err(p.missing("return type (->)"))
    };

    let lends = eat_lends(p).map(|kw| LendsClause::parse(p, kw));
    let throws = eat_throws(p).map(|kw| ThrowsClause::parse(p, kw));

    Signature {
        kw,
        name,
        generics,
        params,
        ret,
        lends,
        throws,
    }
}

fn function_def(
    p: &mut Parser<'_, '_>,
    mark: Mark,
    docs: Vec<DocPart>,
    FunctionPrefixes {
        macro_kw,
        inline_kw,
        modifier,
        rust_crate,
    }: FunctionPrefixes,
    kw: Token!["function"],
) -> Id<FunctionDef> {
    let sig = signature(p, kw);
    let docs = sig.function_docs(p, docs);
    let body = match (p.cur.eat::<punct::LBrace>(), modifier) {
        (Some(l), _) => Some(Ok(AnyFunctionBody::Expr(block(p, l)))),
        (None, Some(_)) => {
            reject_trailing_attributes(p);
            None
        }
        (None, None) => Some(Err(p.missing("function body"))),
    };
    p.alloc(
        mark,
        FunctionDef {
            docs,
            macro_kw,
            inline_kw,
            modifier,
            rust_crate,
            kw: sig.kw,
            name: sig.name,
            generics: sig.generics,
            params: sig.params,
            ret: sig.ret,
            lends: sig.lends,
            throws: sig.throws,
            body,
        },
    )
}

fn interface_method(
    p: &mut Parser<'_, '_>,
    mark: Mark,
    docs: Vec<DocPart>,
    prefixes: FunctionPrefixes,
    kw: Token!["function"],
) -> AnyInterfaceMember {
    if prefixes.modifier.is_some() || prefixes.macro_kw.is_some() {
        return AnyInterfaceMember::Method(function_def(p, mark, docs, prefixes, kw));
    }
    let inline_kw = prefixes.inline_kw;
    let sig = signature(p, kw);
    if let Some(l) = p.cur.eat::<punct::LBrace>() {
        let docs = sig.function_docs(p, docs);
        let body = Some(Ok(AnyFunctionBody::Expr(block(p, l))));
        return AnyInterfaceMember::Method(p.alloc(
            mark,
            FunctionDef {
                docs,
                macro_kw: None,
                inline_kw,
                modifier: None,
                rust_crate: None,
                kw: sig.kw,
                name: sig.name,
                generics: sig.generics,
                params: sig.params,
                ret: sig.ret,
                lends: sig.lends,
                throws: sig.throws,
                body,
            },
        ));
    }
    let docs = alloc_docs(p, docs, DocOwner::Other);
    let docs = p.out.alloc_list(docs);
    reject_trailing_attributes(p);
    let semi = p.cur.eat::<punct::Semicolon>();
    AnyInterfaceMember::MethodSig(p.alloc(
        mark,
        MethodSig {
            docs,
            inline_kw,
            kw: sig.kw,
            name: sig.name,
            generics: sig.generics,
            params: sig.params,
            ret: sig.ret,
            lends: sig.lends,
            throws: sig.throws,
            semi,
        },
    ))
}

fn enum_def(
    p: &mut Parser<'_, '_>,
    mark: Mark,
    docs: Vec<AnyDoc>,
    kw: Token!["enum"],
) -> Id<EnumDef> {
    {
        let docs = p.out.alloc_list(docs);
        let name = expect_name(p, "enum name");
        let l = match p.expect::<punct::LBrace>() {
            Ok(l) => l,
            Err(missing) => {
                let members = p.out.alloc_list(Vec::new());
                return p.alloc(
                    mark,
                    EnumDef {
                        docs,
                        kw,
                        name,
                        l: Err(missing),
                        members,
                        r: Err(missing),
                    },
                );
            }
        };
        let mut members = Vec::new();
        while !p.cur.at(TokenKind::RBrace) && !p.cur.at_end() {
            // A top-level keyword means the closing brace is missing.
            if at_next_item(p, at_top_level_keyword) {
                break;
            }
            let docs = leading_docs(p);
            if !at_top_level_keyword(p.cur)
                && let Some(name) = p.cur.eat_set::<NameToken>(Ident::KINDS)
            {
                members.push(AnyEnumMember::Variant(EnumVariant::parse(p, (docs, name))));
            } else {
                members.extend(reject_docs(p, &docs).map(AnyEnumMember::Bogus));
                // After trailing docs the body may be over: nothing to skip.
                if at_top_level_keyword(p.cur) || p.cur.at(TokenKind::RBrace) || p.cur.at_end() {
                    break;
                }
                members.push(AnyEnumMember::Bogus(
                    p.bogus_one("Unexpected token in enum body"),
                ));
            }
        }
        let members = p.out.alloc_list(members);
        let r = p.expect::<punct::RBrace>();
        p.alloc(
            mark,
            EnumDef {
                docs,
                kw,
                name,
                l: Ok(l),
                members,
                r,
            },
        )
    }
}

impl Parse for EnumVariant {
    type Head = (Vec<DocPart>, Token![NameToken]);
    fn parse(p: &mut Parser<'_, '_>, (docs, name): Self::Head) -> Id<Self> {
        let mark = prefixed_mark(&docs, name);
        let docs = alloc_docs(p, docs, DocOwner::Data);
        let docs = p.out.alloc_list(docs);
        let name = p.name(name);
        // `A int | string` is a type annotation (an error), `A\n    B` is the
        // next variant: a following name is a type only when a modifier
        // follows it; literals and `(` can only be types.
        let has_type_annotation = if p.cur.at_ident() {
            matches!(
                p.cur.kind(1),
                Some(TokenKind::Pipe | TokenKind::LBracket | TokenKind::Question | TokenKind::Less)
            )
        } else {
            p.cur.at_in::<StringToken>()
                || matches!(
                    p.cur.kind(0),
                    Some(
                        TokenKind::Bigint
                            | TokenKind::Integer
                            | TokenKind::Float
                            | TokenKind::LParen
                    )
                )
        };
        if has_type_annotation {
            let ty_mark = p.cur.mark();
            p.discard(|p| {
                let _ = any_type(p);
            });
            let range = p.cur.text_range(p.cur.range_from(ty_mark));
            p.error("enum variants cannot have type annotations", range);
        }
        reject_trailing_attributes(p);
        let sep = p.cur.eat_in::<MemberSep>();
        p.alloc(mark, EnumVariant { docs, name, sep })
    }
}

fn class_def(
    p: &mut Parser<'_, '_>,
    mark: Mark,
    docs: Vec<AnyDoc>,
    rust: Option<Token!["rust"]>,
    rust_crate: Option<Id<StringLit>>,
    kw: Token!["class"],
) -> Id<ClassDef> {
    {
        let docs = p.out.alloc_list(docs);
        let name = expect_name(p, "class name");
        let generics = p
            .cur
            .eat::<punct::Less>()
            .map(|l| GenericParamList::parse(p, l));
        let l = match p.expect::<punct::LBrace>() {
            Ok(l) => l,
            Err(missing) => {
                let members = p.out.alloc_list(Vec::new());
                return p.alloc(
                    mark,
                    ClassDef {
                        docs,
                        rust,
                        rust_crate,
                        kw,
                        name,
                        generics,
                        l: Err(missing),
                        members,
                        r: Err(missing),
                    },
                );
            }
        };
        let mut members = Vec::new();
        while !p.cur.at(TokenKind::RBrace) && !p.cur.at_end() {
            if at_next_item(p, class_body_ends) {
                break;
            }
            let member_mark = p.cur.mark();
            let docs = leading_docs(p);
            let prefixes = eat_function_prefixes(p);
            if let Some(kw) = p.cur.eat::<kw::Function>() {
                members.push(AnyClassMember::Method(function_def(
                    p,
                    member_mark,
                    docs,
                    prefixes,
                    kw,
                )));
                continue;
            }
            if !at_implements_field(p.cur)
                && let Some(kw) = p.cur.eat_in::<ImplementsKw>()
            {
                members.push(AnyClassMember::Implements(ImplementsBlock::parse(
                    p,
                    (docs, kw),
                )));
            } else if let Some(mut_kw) = eat_field_mut(p, MEMBER_NAME, false)
                && let Some(name) = p.cur.eat_set::<NameToken>(MEMBER_NAME)
            {
                members.push(AnyClassMember::Field(Field::parse(
                    p,
                    (docs, Some(mut_kw), name),
                )));
            } else if let Some(name) = p.cur.eat_set::<NameToken>(MEMBER_NAME) {
                members.push(AnyClassMember::Field(Field::parse(p, (docs, None, name))));
            } else {
                members.extend(reject_docs(p, &docs).map(AnyClassMember::Bogus));
                if p.cur.at(TokenKind::RBrace) || p.cur.at_end() {
                    break;
                }
                members.push(AnyClassMember::Bogus(
                    p.bogus_one("Unexpected token in class body"),
                ));
            }
        }
        let members = p.out.alloc_list(members);
        let r = p.expect::<punct::RBrace>();
        p.alloc(
            mark,
            ClassDef {
                docs,
                rust,
                rust_crate,
                kw,
                name,
                generics,
                l: Ok(l),
                members,
                r,
            },
        )
    }
}

fn eat_field_mut(
    p: &mut Parser<'_, '_>,
    name_set: KindSet,
    allow_as_link: bool,
) -> Option<Token![Mut]> {
    if !p.cur.at(TokenKind::Mut)
        || p.cur.newline_between_sig(p.cur.pos(), p.cur.pos() + 1)
        || !p.cur.kind(1).is_some_and(|k| name_set.contains(k))
    {
        return None;
    }
    if allow_as_link && p.cur.nth_is(1, TokenKind::As) && !p.cur.nth_is(2, TokenKind::Colon) {
        return None;
    }
    p.cur.eat::<ctx::Mut>()
}

impl Parse for Field {
    type Head = (Vec<DocPart>, Option<Token![Mut]>, Token![NameToken]);
    fn parse(p: &mut Parser<'_, '_>, (docs, mut_kw, name): Self::Head) -> Id<Self> {
        let mark = match mut_kw {
            Some(mut_kw) => prefixed_mark(&docs, mut_kw),
            None => prefixed_mark(&docs, name),
        };
        let docs = alloc_docs(p, docs, DocOwner::Data);
        let docs = p.out.alloc_list(docs);
        let name = p.name(name);
        let (colon, ty) = colon_type(p);
        reject_trailing_attributes(p);
        let sep = p.cur.eat_in::<MemberSep>();
        p.alloc(
            mark,
            Field {
                docs,
                mut_kw,
                name,
                colon,
                ty,
                sep,
            },
        )
    }
}

fn interface_def(
    p: &mut Parser<'_, '_>,
    mark: Mark,
    docs: Vec<AnyDoc>,
    kw: Token!["interface"],
) -> Id<InterfaceDef> {
    {
        let docs = p.out.alloc_list(docs);
        let name = expect_name(p, "interface name");
        let generics = p
            .cur
            .eat::<punct::Less>()
            .map(|l| GenericParamList::parse(p, l));
        let requires = p
            .cur
            .eat::<kw::Requires>()
            .map(|kw| RequiresClause::parse(p, kw));
        let l = match p.expect::<punct::LBrace>() {
            Ok(l) => l,
            Err(missing) => {
                let members = p.out.alloc_list(Vec::new());
                return p.alloc(
                    mark,
                    InterfaceDef {
                        docs,
                        kw,
                        name,
                        generics,
                        requires,
                        l: Err(missing),
                        members,
                        r: Err(missing),
                    },
                );
            }
        };
        let mut members = Vec::new();
        while !p.cur.at(TokenKind::RBrace) && !p.cur.at_end() {
            if at_next_item(p, method_body_ends) {
                break;
            }
            let member_mark = p.cur.mark();
            let docs = leading_docs(p);
            let prefixes = eat_function_prefixes(p);
            if let Some(kw) = p.cur.eat::<kw::Function>() {
                members.push(interface_method(p, member_mark, docs, prefixes, kw));
                continue;
            }
            if let Some(kw) = p.cur.eat::<ctx::Type>() {
                members.push(AnyInterfaceMember::AssocType(AssocTypeDecl::parse(
                    p,
                    (docs, kw),
                )));
            } else if let Some(mut_kw) = eat_field_mut(p, Ident::KINDS, false)
                && let Some(name) = p.cur.eat_set::<NameToken>(Ident::KINDS)
            {
                members.push(AnyInterfaceMember::Field(Field::parse(
                    p,
                    (docs, Some(mut_kw), name),
                )));
            } else if let Some(name) = p.cur.eat_set::<NameToken>(Ident::KINDS) {
                members.push(AnyInterfaceMember::Field(Field::parse(
                    p,
                    (docs, None, name),
                )));
            } else {
                members.extend(reject_docs(p, &docs).map(AnyInterfaceMember::Bogus));
                // After trailing docs the body may be over: nothing to skip.
                if at_top_level_keyword(p.cur) || p.cur.at(TokenKind::RBrace) || p.cur.at_end() {
                    break;
                }
                members.push(AnyInterfaceMember::Bogus(
                    p.bogus_one("Unexpected token in interface body"),
                ));
            }
        }
        let members = p.out.alloc_list(members);
        let r = p.expect::<punct::RBrace>();
        p.alloc(
            mark,
            InterfaceDef {
                docs,
                kw,
                name,
                generics,
                requires,
                l: Ok(l),
                members,
                r,
            },
        )
    }
}

impl Parse for RequiresClause {
    type Head = Token!["requires"];
    fn parse(p: &mut Parser<'_, '_>, kw: Self::Head) -> Id<Self> {
        let mark = Mark::of(kw);
        let types = if is_at_type_start(p.cur)
            && let Ok(first) = any_type(p)
        {
            Ok(p.sep1_list(first, |p| {
                if p.cur.at(TokenKind::LBrace) {
                    None
                } else if is_at_type_start(p.cur) {
                    any_type(p).ok()
                } else {
                    p.unexpected("interface name");
                    None
                }
            }))
        } else {
            Err(p.missing("interface name"))
        };
        p.alloc(mark, RequiresClause { kw, types })
    }
}

impl Parse for ImplementsBlock {
    type Head = (Vec<DocPart>, Token![ImplementsKw]);
    fn parse(p: &mut Parser<'_, '_>, (docs, kw): Self::Head) -> Id<Self> {
        let mark = prefixed_mark(&docs, kw);
        let docs = alloc_docs(p, docs, DocOwner::Other);
        let docs = p.out.alloc_list(docs);
        let target = if is_at_type_start(p.cur) {
            any_type(p)
        } else {
            Err(p.missing("interface name"))
        };
        let l = match p.expect::<punct::LBrace>() {
            Ok(l) => l,
            Err(missing) => {
                let members = p.out.alloc_list(Vec::new());
                return p.alloc(
                    mark,
                    ImplementsBlock {
                        docs,
                        kw,
                        target,
                        l: Err(missing),
                        members,
                        r: Err(missing),
                    },
                );
            }
        };
        let members = impl_members(p);
        let r = p.expect::<punct::RBrace>();
        p.alloc(
            mark,
            ImplementsBlock {
                docs,
                kw,
                target,
                l: Ok(l),
                members,
                r,
            },
        )
    }
}

impl Parse for ImplementsFor {
    type Head = (
        Vec<DocPart>,
        Option<Token!["default"]>,
        Token![ImplementsKw],
    );
    fn parse(p: &mut Parser<'_, '_>, (docs, default_kw, kw): Self::Head) -> Id<Self> {
        let mark = match default_kw {
            Some(default_kw) => prefixed_mark(&docs, default_kw),
            None => prefixed_mark(&docs, kw),
        };
        let docs = alloc_docs(p, docs, DocOwner::Other);
        let docs = p.out.alloc_list(docs);
        let generics = p
            .cur
            .eat::<punct::Less>()
            .map(|l| GenericParamList::parse(p, l));
        let target = if is_at_type_start(p.cur) {
            any_type(p)
        } else {
            Err(p.missing("interface name"))
        };
        let for_kw = p.expect::<kw::For>();
        let self_ty = if is_at_type_start(p.cur) {
            any_type(p)
        } else {
            Err(p.missing("target type"))
        };
        let l = match p.expect::<punct::LBrace>() {
            Ok(l) => l,
            Err(missing) => {
                let members = p.out.alloc_list(Vec::new());
                return p.alloc(
                    mark,
                    ImplementsFor {
                        docs,
                        default_kw,
                        kw,
                        generics,
                        target,
                        for_kw,
                        self_ty,
                        l: Err(missing),
                        members,
                        r: Err(missing),
                    },
                );
            }
        };
        let members = impl_members(p);
        let r = p.expect::<punct::RBrace>();
        p.alloc(
            mark,
            ImplementsFor {
                docs,
                default_kw,
                kw,
                generics,
                target,
                for_kw,
                self_ty,
                l: Ok(l),
                members,
                r,
            },
        )
    }
}

fn impl_members(p: &mut Parser<'_, '_>) -> List<AnyImplMember> {
    let mut members = Vec::new();
    while !p.cur.at(TokenKind::RBrace) && !p.cur.at_end() {
        if at_next_item(p, method_body_ends) {
            break;
        }
        let member_mark = p.cur.mark();
        let before = p.cur.pos();
        let member = p.attempt(|p| {
            let docs = leading_docs(p);
            let prefixes = eat_function_prefixes(p);
            if let Some(kw) = p.cur.eat::<kw::Function>() {
                return Ok(AnyImplMember::Method(function_def(
                    p,
                    member_mark,
                    docs,
                    prefixes,
                    kw,
                )));
            }
            if let Some(kw) = p.cur.eat::<ctx::Type>() {
                Ok(AnyImplMember::AssocType(AssocTypeDef::parse(p, (docs, kw))))
            } else if !at_top_level_keyword(p.cur)
                && let Some(mut_kw) = eat_field_mut(p, MEMBER_NAME, true)
                && let Some(name) = p.cur.eat_set::<NameToken>(MEMBER_NAME)
            {
                Ok(AnyImplMember::Field(Field::parse(
                    p,
                    (docs, Some(mut_kw), name),
                )))
            } else if !at_top_level_keyword(p.cur)
                && let Some(name) = p.cur.eat_set::<NameToken>(MEMBER_NAME)
            {
                Ok(match p.cur.eat::<ctx::As>() {
                    Some(as_kw) => {
                        AnyImplMember::FieldLink(InterfaceFieldLink::parse(p, (docs, name, as_kw)))
                    }
                    None => AnyImplMember::Field(Field::parse(p, (docs, None, name))),
                })
            } else if let Some(bogus) = reject_docs(p, &docs) {
                Ok(AnyImplMember::Bogus(bogus))
            } else if at_top_level_keyword(p.cur) {
                Err(p.unexpected_error("field or method definition expected in `implements` block"))
            } else {
                Ok(AnyImplMember::Bogus(p.bogus_one(
                    "field or method definition expected in `implements` block",
                )))
            }
        });
        members.push(match member {
            Ok(member) => member,
            Err(error) => AnyImplMember::Bogus(p.bogus_since(member_mark, error)),
        });
        if p.cur.pos() == before && !p.cur.at(TokenKind::RBrace) && !p.cur.at_end() {
            p.cur.skip();
        }
    }
    p.out.alloc_list(members)
}

impl Parse for InterfaceFieldLink {
    type Head = (Vec<DocPart>, Token![NameToken], Token!["as"]);
    fn parse(p: &mut Parser<'_, '_>, (docs, iface_field, as_kw): Self::Head) -> Id<Self> {
        let mark = prefixed_mark(&docs, iface_field);
        let docs = alloc_docs(p, docs, DocOwner::Other);
        let docs = p.out.alloc_list(docs);
        let iface_field = p.name(iface_field);
        let as_kw = Ok(as_kw);
        let class_field = p.expect_name(MEMBER_NAME, "class field name");
        reject_trailing_attributes(p);
        let sep = p.cur.eat_in::<MemberSep>();
        p.alloc(
            mark,
            InterfaceFieldLink {
                docs,
                iface_field,
                as_kw,
                class_field,
                sep,
            },
        )
    }
}

impl Parse for AssocTypeDecl {
    type Head = (Vec<DocPart>, Token!["type"]);
    fn parse(p: &mut Parser<'_, '_>, (docs, kw): Self::Head) -> Id<Self> {
        let mark = prefixed_mark(&docs, kw);
        let docs = alloc_docs(p, docs, DocOwner::Other);
        let docs = p.out.alloc_list(docs);
        let name = expect_name(p, "associated type name");
        let bound = p.cur.eat::<kw::Extends>().map(|kw| {
            let ty = if is_at_type_start(p.cur) {
                any_type(p)
            } else {
                Err(p.missing("associated type bound"))
            };
            AssocBound { kw, ty }
        });
        let default = p.cur.eat::<punct::Equals>().map(|eq| {
            let ty = if is_at_type_start(p.cur) {
                any_type(p)
            } else {
                Err(p.missing("associated type binding"))
            };
            AssocDefault { eq, ty }
        });
        reject_trailing_attributes(p);
        let sep = p.cur.eat_in::<MemberSep>();
        p.alloc(
            mark,
            AssocTypeDecl {
                docs,
                kw,
                name,
                bound,
                default,
                sep,
            },
        )
    }
}

impl Parse for AssocTypeDef {
    type Head = (Vec<DocPart>, Token!["type"]);
    fn parse(p: &mut Parser<'_, '_>, (docs, kw): Self::Head) -> Id<Self> {
        let mark = prefixed_mark(&docs, kw);
        let docs = alloc_docs(p, docs, DocOwner::Other);
        let docs = p.out.alloc_list(docs);
        let name = expect_name(p, "associated type name");
        if p.cur.at(TokenKind::Extends) {
            p.error_here("associated type bounds are only allowed on interface declarations");
            p.discard(|p| {
                p.cur.skip();
                if is_at_type_start(p.cur) {
                    let _rejected = any_type(p);
                } else {
                    p.unexpected("associated type bound");
                }
            });
        }
        let (eq, ty) = match p.cur.eat::<punct::Equals>() {
            Some(eq) => {
                let ty = if is_at_type_start(p.cur) {
                    any_type(p)
                } else {
                    Err(p.missing("associated type binding"))
                };
                (Ok(eq), ty)
            }
            None => {
                let missing = p.missing("associated type binding (`= Type`)");
                (Err(missing), Err(missing))
            }
        };
        reject_trailing_attributes(p);
        let sep = p.cur.eat_in::<MemberSep>();
        p.alloc(
            mark,
            AssocTypeDef {
                docs,
                kw,
                name,
                eq,
                ty,
                sep,
            },
        )
    }
}

impl Parse for TypeAliasDef {
    type Head = (Vec<DocPart>, Token!["type"]);
    fn parse(p: &mut Parser<'_, '_>, (docs, kw): Self::Head) -> Id<Self> {
        let mark = prefixed_mark(&docs, kw);
        let docs = alloc_docs(p, docs, DocOwner::Other);
        let docs = p.out.alloc_list(docs);
        let name = expect_name(p, "type alias name");
        let generics = p
            .cur
            .eat::<punct::Less>()
            .map(|l| GenericParamList::parse(p, l));
        let eq = p.expect::<punct::Equals>();
        let ty = any_type(p);
        reject_unmatched_greater(p);
        reject_trailing_attributes(p);
        let semi = p.cur.eat::<punct::Semicolon>();
        p.alloc(
            mark,
            TypeAliasDef {
                docs,
                kw,
                name,
                generics,
                eq,
                ty,
                semi,
            },
        )
    }
}

fn try_recover_invalid_block(p: &mut Parser<'_, '_>) -> Option<Id<Bogus>> {
    if !(p.cur.at_ident() && p.cur.nth_is_ident(1) && p.cur.nth_is(2, TokenKind::LBrace)) {
        return None;
    }
    let keyword = p.cur.text_at(0).unwrap_or_default();
    let error = ParseError::InvalidSyntax {
        message: format!("unknown keyword `{keyword}`; expected a top-level declaration"),
        range: p.cur.error_range(),
    };
    let mark = p.cur.mark();
    p.cur.skip();
    p.cur.skip();
    p.cur.skip_balanced_braces(at_item_head);
    Some(p.bogus_since(mark, error))
}

fn try_recover_invalid_assignment_item(p: &mut Parser<'_, '_>) -> Option<Id<Bogus>> {
    if !(p.cur.at_ident() && p.cur.nth_is_ident(1) && p.cur.nth_is(2, TokenKind::Equals)) {
        return None;
    }
    let keyword = p.cur.text_at(0).unwrap_or_default();
    let error = ParseError::InvalidSyntax {
        message: format!("unknown keyword `{keyword}`; expected a top-level declaration"),
        range: p.cur.error_range(),
    };
    let mark = p.cur.mark();
    p.cur.skip();
    p.cur.skip();
    p.cur.skip();
    while !p.cur.at_end() && !p.cur.at_set(INVALID_ALIAS_END) && !at_item_start(p.cur) {
        p.cur.skip();
    }
    Some(p.bogus_since(mark, error))
}

fn looks_like_interface_declaration_start(cur: Cursor<'_>) -> bool {
    if !(cur.at(TokenKind::Interface) && cur.nth_is_ident(1)) {
        return false;
    }
    let mut i = cur.pos() + 2;
    while let Some(kind) = cur.kind_at_sig(i) {
        match kind {
            TokenKind::LBrace => return true,
            TokenKind::RBrace | TokenKind::Semicolon => return false,
            _ => i += 1,
        }
    }
    false
}

/// Where a `test`/`testset` is written: at the top level, or as a statement
/// in a testset's body — where its name may be a computed expression, so
/// only the item position reports a bare word as a mistaken unquoted name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TestPosition {
    Item,
    Stmt,
}

pub(crate) fn test_def(
    p: &mut Parser<'_, '_>,
    docs: Vec<DocPart>,
    kw: Token![TestKw],
    position: TestPosition,
) -> Id<TestDef> {
    let mark = prefixed_mark(&docs, kw);
    let docs = alloc_docs(p, docs, DocOwner::Other);
    let docs = p.out.alloc_list(docs);
    let what = if p.cur.tokens().kind(kw.idx) == TokenKind::Test {
        "test"
    } else {
        "testset"
    };
    if position == TestPosition::Item
        && p.cur.at_set(crate::lookahead::PLAIN_WORD)
        && (p.cur.nth_is(1, TokenKind::LBrace) || p.cur.nth_is(1, TokenKind::With))
    {
        let name = p.cur.text_at(0).unwrap_or_default();
        p.error_here(format!(
            "{what} names must be quoted strings: `{what} \"{name}\"`"
        ));
    }
    let r = Restrictions::STATEMENT.before_body();
    let name = if at_expression_start(p.cur) {
        expr(p, r)
    } else {
        Err(p.missing("expression"))
    };
    let with = p.cur.eat::<ctx::With>().map(|kw| with_clause(p, kw, r));
    let body = body_block(p, &format!("{what} body"));
    p.alloc(
        mark,
        TestDef {
            docs,
            kw,
            name,
            with,
            body,
        },
    )
}

pub(crate) fn source_file(p: &mut Parser<'_, '_>) -> Id<SourceFile> {
    let mark = p.cur.mark();
    let mut items = Vec::new();
    while !p.cur.at_end() {
        items.push(item(p));
    }
    diagnose_unclosed_block_comments(p);
    let mark = items.first().map_or(mark, |item| p.mark_of_any(item));
    let items = p.out.alloc_list(items);
    p.alloc(mark, SourceFile { items })
}

fn item(p: &mut Parser<'_, '_>) -> AnyItem {
    let mark = p.cur.mark();
    let item = p.attempt(|p| {
        let docs = leading_docs(p);
        let (rust, class_rust_crate) = eat_rust_class(p);
        let prefixes = if rust.is_none() {
            eat_function_prefixes(p)
        } else {
            FunctionPrefixes::default()
        };
        if let Some(kw) = p.cur.eat::<kw::Enum>() {
            let docs = alloc_docs(p, docs, DocOwner::Data);
            Ok(AnyItem::Enum(enum_def(p, mark, docs, kw)))
        } else if let Some(kw) = p.cur.eat::<kw::Class>() {
            let docs = alloc_docs(p, docs, DocOwner::Data);
            Ok(AnyItem::Class(class_def(
                p,
                mark,
                docs,
                rust,
                class_rust_crate,
                kw,
            )))
        } else if let Some(kw) = p.cur.eat::<kw::Interface>() {
            let docs = alloc_docs(p, docs, DocOwner::Interface);
            Ok(AnyItem::Interface(interface_def(p, mark, docs, kw)))
        } else if let Some(kw) = p.cur.eat::<kw::Function>() {
            Ok(AnyItem::Function(function_def(p, mark, docs, prefixes, kw)))
        } else {
            Ok(unattributed_item(p, docs))
        }
    });
    match item {
        Ok(item) => item,
        Err(error) => AnyItem::Bogus(p.bogus_since(mark, error)),
    }
}

fn unattributed_item(p: &mut Parser<'_, '_>, docs: Vec<DocPart>) -> AnyItem {
    if at_default_implements(p.cur)
        && let Some(default_kw) = p.cur.eat::<ctx::Default>()
        && let Some(kw) = p.cur.eat_in::<ImplementsKw>()
    {
        return AnyItem::ImplementsFor(ImplementsFor::parse(p, (docs, Some(default_kw), kw)));
    } else if let Some(kw) = p.cur.eat_in::<ImplementsKw>() {
        return AnyItem::ImplementsFor(ImplementsFor::parse(p, (docs, None, kw)));
    } else if let Some(kw) = p.cur.eat_in::<TestKw>() {
        return AnyItem::Test(test_def(p, docs, kw, TestPosition::Item));
    } else if let Some(kw) = p.cur.eat::<ctx::Type>() {
        return AnyItem::TypeAlias(TypeAliasDef::parse(p, (docs, kw)));
    } else if at_global_def(p.cur)
        && let Some(kw) = p.cur.eat::<ctx::Global>()
    {
        return AnyItem::Global(GlobalDef::parse(p, (docs, kw)));
    } else if !at_let_type(p.cur)
        && let Some(introducer) = eat_binding_introducer(p)
    {
        return AnyItem::Let(let_item(p, docs, introducer));
    }
    if let Some(bogus) = reject_docs(p, &docs) {
        return AnyItem::Bogus(bogus);
    }
    if at_let_type(p.cur)
        && let Some(let_kw) = p.cur.eat::<kw::Let>()
        && let Some(type_kw) = p.cur.eat::<ctx::Type>()
    {
        AnyItem::TypeBinding(TypeBindingStmt::parse(p, (let_kw, type_kw)))
    } else if let Some(bogus) = try_recover_invalid_block(p) {
        AnyItem::Bogus(bogus)
    } else if let Some(bogus) = try_recover_invalid_assignment_item(p) {
        AnyItem::Bogus(bogus)
    } else {
        let mark = p.cur.mark();
        let error = p.unexpected_error("top-level declaration");
        p.cur.skip();
        while !p.cur.at_end() && !at_item_start(p.cur) {
            p.cur.skip();
        }
        AnyItem::Bogus(p.bogus_since(mark, error))
    }
}

/// Whether an item that ends the body around it, as `ends` says, begins at the
/// cursor. Its docs and attributes come first.
fn at_next_item(p: &mut Parser<'_, '_>, ends: impl Fn(Cursor<'_>) -> bool) -> bool {
    let start = p.cur;
    leading_docs(p);
    let is_next = ends(p.cur);
    p.cur = start;
    is_next
}

/// Whether the body of an interface or `implements` is missing its `}`.
fn method_body_ends(cur: Cursor<'_>) -> bool {
    at_top_level_keyword(cur) && !cur.at(TokenKind::Function)
}

/// Whether a class body is missing its `}`: a top-level keyword (other than
/// the members a class may hold) starts here. `interface` is also a member
/// name, so its declaration shape decides.
fn class_body_ends(cur: Cursor<'_>) -> bool {
    let recover_top_level_item = if cur.at(TokenKind::Interface) {
        looks_like_interface_declaration_start(cur)
    } else {
        cur.at_set(TOP_LEVEL_KEYWORD)
    };
    recover_top_level_item
        && !cur.at(TokenKind::Function)
        && !cur.at(TokenKind::Implements)
        && !cur.at(TokenKind::Implement)
}

impl Parse for GlobalDef {
    type Head = (Vec<DocPart>, Token![Global]);
    fn parse(p: &mut Parser<'_, '_>, (docs, kw): Self::Head) -> Id<Self> {
        let mark = prefixed_mark(&docs, kw);
        let docs = alloc_docs(p, docs, DocOwner::Other);
        let docs = p.out.alloc_list(docs);
        let name = expect_name(p, "binding name");
        let ascription = p.cur.at(TokenKind::Colon).then(|| {
            let ascription_mark = p.cur.mark();
            let (colon, ty) = colon_type(p);
            p.alloc(ascription_mark, TypeAscription { colon, ty })
        });
        let eq = p.expect_as::<punct::Equals>("initializer (=)");
        let init = match eq {
            Ok(_) => expr(p, Restrictions::STATEMENT),
            Err(missing) => Err(missing),
        };
        reject_trailing_attributes(p);
        let semi = p.cur.eat::<punct::Semicolon>();
        p.alloc(
            mark,
            GlobalDef {
                docs,
                kw,
                name,
                ascription,
                eq,
                init,
                semi,
            },
        )
    }
}

fn let_item(
    p: &mut Parser<'_, '_>,
    docs: Vec<DocPart>,
    introducer: BindingIntroducer,
) -> Id<LetItem> {
    let mark = prefixed_mark(&docs, introducer.kw);
    let docs = alloc_docs(p, docs, DocOwner::Other);
    let docs = p.out.alloc_list(docs);
    let stmt = let_stmt(p, introducer, Semi::Own);
    reject_trailing_attributes(p);
    p.alloc(mark, LetItem { docs, stmt })
}

fn diagnose_unclosed_block_comments(p: &mut Parser<'_, '_>) {
    let tokens = p.cur.tokens();
    let unclosed: Vec<TokenIdx> = tokens
        .iter()
        .filter(|&idx| tokens.kind(idx) == TokenKind::UnclosedBlockComment)
        .collect();
    for idx in unclosed {
        let range = p.cur.token_range(idx);
        p.error(
            "unclosed block comment: expected `*/` before the end of the file",
            range,
        );
    }
}
