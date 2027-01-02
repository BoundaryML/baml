use baml_syntax::{
    Token,
    nodes::{
        AnyExpr, AnyLiteralTypeValue, AnyType, AnyTypeArg, ArrayType, AssocTypeBinding,
        BacktickString, FunctionType, FunctionTypeParam, FunctionTypeParamName, LendsClause,
        LendsEntry, LiteralType, OptionalType, ParenType, PathType, QualifiedPath, ThrowsClause,
        TupleType, TypeArgs, UnionArm, UnionType,
    },
    token::{
        Ident, KindSet, TokenIdx, TokenKind, TokenSet as _, ctx, lit, punct,
        sets::{FnTypeModifier, LiteralTypeToken, NameToken, ParamOwnershipKw, StringToken},
    },
    tree::{AnyNode as _, AnyNodeId, Id, Missing, NodeUnion as _, SepItem, TokenRange},
};

use crate::{
    cursor::{Cursor, Mark},
    error::ParseError,
    expr::{Restrictions, at_expression_start, expr},
    function_union::{self, SigToken},
    items::{StringSite, dotted_name, path_segments, string_token_diagnostics},
    parser::{Parse, Parser},
};

pub(crate) const MEMBER_NAME: KindSet = Ident::KINDS.union(KindSet::new(&[
    TokenKind::Class,
    TokenKind::Enum,
    TokenKind::Function,
    TokenKind::Implement,
    TokenKind::Extends,
    TokenKind::Requires,
    TokenKind::Interface,
]));
const _: () = assert!(MEMBER_NAME.is_subset(NameToken::KINDS));

use crate::lookahead::{
    PATH_SEGMENT, at_fn_type_head, at_lends_clause, at_sig, at_throws_clause,
    looks_like_capture_list,
};
const _: () = assert!(PATH_SEGMENT.is_subset(NameToken::KINDS));

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TypeOpts {
    pub(crate) allow_lends: bool,
    pub(crate) stop_at_capture: bool,
}

impl TypeOpts {
    pub(crate) const DEFAULT: Self = Self {
        allow_lends: true,
        stop_at_capture: false,
    };
    pub(crate) const NO_LENDS: Self = Self {
        allow_lends: false,
        stop_at_capture: false,
    };
    pub(crate) const STOP_AT_CAPTURE: Self = Self {
        allow_lends: true,
        stop_at_capture: true,
    };
}

const NUMBER: KindSet = KindSet::new(&[TokenKind::Bigint, TokenKind::Integer, TokenKind::Float]);

const TYPE_START_PUNCT: KindSet = KindSet::new(&[TokenKind::LParen, TokenKind::Less]);

pub(crate) fn reject_unmatched_greater(p: &mut Parser<'_, '_>) {
    let mark = p.cur.mark();
    let mut extra = 0usize;
    while p.cur.at(TokenKind::Greater) {
        p.cur.skip();
        extra += 1;
    }
    if extra > 0 {
        let tokens = p.cur.range_from(mark);
        let range = p.cur.text_range(tokens);
        p.error(
            format!("unmatched `>` in type expression (found {extra} extra)"),
            range,
        );
    }
}

pub(crate) fn is_at_type_start(cur: Cursor<'_>) -> bool {
    // `throws` ends a type; it never begins one.
    (cur.at_ident() && !cur.at(TokenKind::Throws))
        || cur.at_in::<StringToken>()
        || cur.at_set(NUMBER)
        || cur.at_set(TYPE_START_PUNCT)
        || (cur.at(TokenKind::Minus) && cur.kind(1).is_some_and(|k| NUMBER.contains(k)))
}

fn type_mark(p: &Parser<'_, '_>, ty: AnyType) -> Mark {
    let id = ty
        .any_node_id()
        .unwrap_or_else(|| unreachable!("every `AnyType` alternative is a node"));
    Mark::at(p.out.span(id).start())
}

pub(crate) fn any_type(p: &mut Parser<'_, '_>) -> Result<AnyType, Missing> {
    any_type_with(p, TypeOpts::DEFAULT)
}

pub(crate) fn any_type_with(p: &mut Parser<'_, '_>, opts: TypeOpts) -> Result<AnyType, Missing> {
    let ty = type_expr(p, opts)?;
    report_ambiguous_unions(p, ty);
    Ok(ty)
}

pub(crate) fn type_operand(p: &mut Parser<'_, '_>) -> Result<AnyType, Missing> {
    let ty = type_postfix(p, TypeOpts::DEFAULT)?;
    report_ambiguous_unions(p, ty);
    Ok(ty)
}

fn type_expr(p: &mut Parser<'_, '_>, opts: TypeOpts) -> Result<AnyType, Missing> {
    p.enter_nesting("a type")?;
    let result = type_expr_at(p, opts);
    p.leave_nesting();
    result
}

fn type_expr_at(p: &mut Parser<'_, '_>, opts: TypeOpts) -> Result<AnyType, Missing> {
    let first = type_postfix(p, opts)?;
    if !p.cur.at(TokenKind::Pipe) || (opts.stop_at_capture && looks_like_capture_list(p.cur)) {
        return Ok(first);
    }
    let mark = type_mark(p, first);
    let mut arms = Vec::new();
    while !(opts.stop_at_capture && looks_like_capture_list(p.cur))
        && let Some(pipe) = p.cur.eat::<punct::Pipe>()
    {
        let ty = type_postfix(p, opts);
        let ended = ty.is_err();
        arms.push(UnionArm { pipe, ty });
        if ended {
            break;
        }
    }
    let mut arms = arms.into_iter();
    let first_arm = arms
        .next()
        .unwrap_or_else(|| unreachable!("entered at a pipe"));
    let arms = p.out.alloc_list1(first_arm, arms.collect());
    Ok(AnyType::Union(p.alloc(mark, UnionType { first, arms })))
}

fn type_postfix(p: &mut Parser<'_, '_>, opts: TypeOpts) -> Result<AnyType, Missing> {
    let mut ty = type_primary(p, opts)?;
    let mark = type_mark(p, ty);
    loop {
        if let Some(l) = p.cur.eat::<punct::LBracket>() {
            let r = p.expect::<punct::RBracket>();
            ty = AnyType::Array(p.alloc(mark, ArrayType { inner: ty, l, r }));
        } else if let Some(q) = p.cur.eat::<punct::Question>() {
            ty = AnyType::Optional(p.alloc(mark, OptionalType { inner: ty, q }));
        } else {
            return Ok(ty);
        }
    }
}

fn type_primary(p: &mut Parser<'_, '_>, opts: TypeOpts) -> Result<AnyType, Missing> {
    if p.cur.at(TokenKind::Less) {
        p.error_here("a function type cannot declare generic parameters");
        skip_angle_group(&mut p.cur);
        if let Some(l) = p.cur.eat::<punct::LParen>() {
            return Ok(paren_group(p, None, l, opts));
        }
        return Err(p.missing("function type parameter list"));
    }

    if at_fn_type_head(p.cur)
        && let Some(modifier) = p.cur.eat_in::<FnTypeModifier>()
        && let Some(l) = p.cur.eat::<punct::LParen>()
    {
        return Ok(paren_group(p, Some(modifier), l, opts));
    }

    if let Some(token) = p.cur.eat_in::<LiteralTypeToken>() {
        let mark = Mark::of(token);
        let kind = p.cur.tokens().kind(token.idx);
        if StringToken::KINDS.contains(kind) {
            string_token_diagnostics(p, token.idx, StringSite::Literal);
        } else if kind == TokenKind::Float {
            reject_float_literal_type(p, "", token.idx);
        }
        return Ok(AnyType::Literal(p.alloc(
            mark,
            LiteralType {
                minus: None,
                value: AnyLiteralTypeValue::Scalar(token),
            },
        )));
    }
    if let Some(open) = p.cur.eat::<lit::BacktickStart>() {
        p.error(
            "a backtick string is not a type; a literal type is a quoted string or a number",
            p.cur.token_range(open.idx),
        );
        let value = AnyLiteralTypeValue::Backtick(BacktickString::parse(p, open));
        return Ok(AnyType::Literal(
            p.alloc(Mark::of(open), LiteralType { minus: None, value }),
        ));
    }

    if p.cur.at(TokenKind::Minus)
        && p.cur.kind(1).is_some_and(|k| NUMBER.contains(k))
        && let Some(minus) = p.cur.eat::<punct::Minus>()
        && let Some(number) = p.cur.eat_set::<LiteralTypeToken>(NUMBER)
    {
        if p.cur.tokens().kind(number.idx) == TokenKind::Float {
            reject_float_literal_type(p, "-", number.idx);
        }
        let value = AnyLiteralTypeValue::Scalar(number);
        return Ok(AnyType::Literal(p.alloc(
            Mark::of(minus),
            LiteralType {
                minus: Some(minus),
                value,
            },
        )));
    }

    if !p.cur.at(TokenKind::Throws)
        && let Some(head) = p.cur.eat_set::<NameToken>(Ident::KINDS)
    {
        return Ok(AnyType::Path(path_type(p, head)));
    }
    if let Some(l) = p.cur.eat::<punct::LParen>() {
        return Ok(paren_group(p, None, l, opts));
    }
    Err(p.missing("type"))
}

fn reject_float_literal_type(p: &mut Parser<'_, '_>, sign: &str, idx: TokenIdx) {
    let text = p.cur.text_of(idx);
    let range = p.cur.token_range(idx);
    p.error(
        format!("float literal values are not supported: {sign}{text}"),
        range,
    );
}

pub(crate) fn path_type(p: &mut Parser<'_, '_>, head: Token![NameToken]) -> Id<PathType> {
    let mark = Mark::of(head);
    let head = p.name(head);
    let segments = path_segments(p, |p| {
        p.expect_name(PATH_SEGMENT, "type name segment after '.'")
    });
    let complete = segments.last().is_none_or(|segment| segment.name.is_ok());
    let segments = p.out.alloc_list(segments);
    let args = if complete && let Some(l) = p.cur.eat::<punct::Less>() {
        Some(TypeArgs::parse(p, l))
    } else {
        None
    };
    p.alloc(
        mark,
        PathType {
            head,
            segments,
            args,
        },
    )
}

impl Parse for TypeArgs {
    type Head = Token!["<"];
    fn parse(p: &mut Parser<'_, '_>, l: Self::Head) -> Id<Self> {
        if p.cur.at(TokenKind::Greater) {
            p.unexpected("type");
        }
        let args = p.sep_list(TokenKind::Greater, type_arg_or_assoc_binding);
        let r = p.expect::<punct::Greater>();
        p.alloc(Mark::of(l), TypeArgs { l, args, r })
    }
}

fn type_arg_or_assoc_binding(p: &mut Parser<'_, '_>) -> Option<AnyTypeArg> {
    if p.cur.at_ident()
        && p.cur.nth_is(1, TokenKind::Equals)
        && let Some(name) = p.eat_name(Ident::KINDS)
        && let Some(eq) = p.cur.eat::<punct::Equals>()
    {
        let ty = type_expr(p, TypeOpts::DEFAULT);
        let mark = p.mark_of(AnyNodeId::of(name));
        return Some(AnyTypeArg::Binding(
            p.alloc(mark, AssocTypeBinding { name, eq, ty }),
        ));
    }
    type_expr(p, TypeOpts::DEFAULT).ok().map(AnyTypeArg::Type)
}

struct GroupElement {
    mark: Mark,
    end: TokenIdx,
    modifier: Option<Token![ParamOwnershipKw]>,
    name: Option<FunctionTypeParamName>,
    ty: Result<AnyType, Missing>,
    sep: Option<Token![","]>,
}

fn paren_group(
    p: &mut Parser<'_, '_>,
    modifier: Option<Token![FnTypeModifier]>,
    l: Token!["("],
    opts: TypeOpts,
) -> AnyType {
    let mark = modifier.map_or(Mark::of(l), Mark::of);
    match p.attempt(|p| paren_group_contents(p, modifier, l, opts)) {
        Ok(ty) => ty,
        Err(error) => AnyType::Bogus(p.bogus_since(mark, error)),
    }
}

fn paren_group_contents(
    p: &mut Parser<'_, '_>,
    modifier: Option<Token![FnTypeModifier]>,
    l: Token!["("],
    opts: TypeOpts,
) -> Result<AnyType, ParseError> {
    let mark = modifier.map_or(Mark::of(l), Mark::of);

    let mut elements: Vec<GroupElement> = Vec::new();
    let mut had_named = false;
    let mut had_modifier = false;
    if !p.cur.at(TokenKind::RParen) {
        loop {
            let element_mark = p.cur.mark();
            let is_as_projection_param = p.cur.nth_is(1, TokenKind::As)
                && !p.cur.nth_is(2, TokenKind::Colon)
                && !p.cur.nth_is(2, TokenKind::Question);
            let param_modifier = if p.cur.at_in::<ParamOwnershipKw>()
                && !at_fn_type_head(p.cur)
                && !p.cur.nth_is(1, TokenKind::Colon)
                && !p.cur.nth_is(1, TokenKind::Question)
                && !is_as_projection_param
                && is_at_type_start(at_sig(p.cur, p.cur.pos() + 1))
            {
                p.cur.eat_in::<ParamOwnershipKw>()
            } else {
                None
            };
            let name = function_type_param_name(p);
            let ty = type_expr(p, TypeOpts::DEFAULT);
            if elements.is_empty()
                && modifier.is_none()
                && param_modifier.is_none()
                && name.is_none()
                && let Ok(base) = ty
                && let Some(as_kw) = p.cur.eat::<ctx::As>()
            {
                return Ok(AnyType::Qualified(qualified_projection(p, l, base, as_kw)));
            }
            had_named |= name.is_some();
            had_modifier |= param_modifier.is_some();
            if name.is_some() {
                reject_function_type_default(p);
            }
            let end = p.cur.end();
            let sep = p.cur.eat::<punct::Comma>();
            let more = sep.is_some() && !p.cur.at(TokenKind::RParen) && !p.cur.at_end();
            elements.push(GroupElement {
                mark: element_mark,
                end,
                modifier: param_modifier,
                name,
                ty,
                sep,
            });
            if !more {
                break;
            }
        }
    }
    recover_to_paren_close(p);
    let r = p.expect::<punct::RParen>();

    if let Some(arrow) = p.cur.eat::<punct::Arrow>() {
        let params: Vec<SepItem<Id<FunctionTypeParam>, punct::Comma>> = elements
            .into_iter()
            .map(|element| SepItem {
                item: p.alloc_to(
                    element.mark,
                    element.end,
                    FunctionTypeParam {
                        modifier: element.modifier,
                        name: element.name,
                        ty: element.ty,
                    },
                ),
                sep: element.sep,
            })
            .collect();
        let params = p.out.alloc_list(params);
        let ret = type_expr(p, opts);
        let lends = if opts.allow_lends {
            eat_lends(p).map(|kw| LendsClause::parse(p, kw))
        } else {
            None
        };
        let throws = eat_throws(p).map(|kw| throws_clause(p, kw, opts));
        return Ok(AnyType::Function(p.alloc(
            mark,
            FunctionType {
                modifier,
                l,
                params,
                r,
                arrow,
                ret,
                lends,
                throws,
            },
        )));
    }

    if modifier.is_none()
        && !had_modifier
        && let [element] = elements.as_slice()
        && element.name.is_none()
        && element.sep.is_none()
    {
        let inner = element.ty;
        return Ok(AnyType::Paren(p.alloc(mark, ParenType { l, inner, r })));
    }

    if modifier.is_none() && !had_modifier && !had_named && !elements.is_empty() {
        let elements = elements
            .into_iter()
            .filter_map(|element| {
                element.ty.ok().map(|item| SepItem {
                    item,
                    sep: element.sep,
                })
            })
            .collect();
        let elements = p.out.alloc_list(elements);
        return Ok(AnyType::Tuple(p.alloc(mark, TupleType { l, elements, r })));
    }

    let message = if had_named || had_modifier || modifier.is_some() {
        "Named parameters in type expression require `->` to form a function type"
    } else {
        "a parenthesized type holds one type; a parameter list needs `->` to form a function type"
    };
    let error = ParseError::InvalidSyntax {
        message: message.to_string(),
        range: p.cur.error_range(),
    };
    Err(error)
}

/// `Base as Interface).member` in expression position after its `(`, the
/// lookahead having seen the shape: the group is the projection's. The
/// shape the lookahead read is read again here with `eat`/`expect`; where
/// the two disagree (the lookahead accepts any `as` inside the parens, the
/// type grammar stops earlier: `(f(x) as I).m`, `([1] as I).m`) the group is
/// one reported `Bogus`, never a wrong node.
pub(crate) fn qualified_path_expr(p: &mut Parser<'_, '_>, l: Token!["("]) -> AnyExpr {
    let base = type_expr(p, TypeOpts::DEFAULT);
    let as_kw = base.is_ok().then(|| p.cur.eat::<ctx::As>()).flatten();
    match (base, as_kw) {
        (Ok(base), Some(as_kw)) => AnyExpr::QualifiedPath(qualified_projection(p, l, base, as_kw)),
        (base, _) => {
            let what = if base.is_ok() {
                "`as` after the type"
            } else {
                "a type before `as`"
            };
            let error = ParseError::InvalidSyntax {
                message: format!(
                    "a qualified projection `(Base as Interface).member` needs {what}"
                ),
                range: p.cur.error_range(),
            };
            p.cur.skip_group_interior();
            let _ = p.cur.eat::<punct::RParen>();
            AnyExpr::Bogus(p.bogus_since(Mark::of(l), error))
        }
    }
}

fn qualified_projection(
    p: &mut Parser<'_, '_>,
    l: Token!["("],
    base: AnyType,
    as_kw: Token!["as"],
) -> Id<QualifiedPath> {
    let iface = type_expr(p, TypeOpts::DEFAULT);
    let r = p.expect::<punct::RParen>();
    let dot = p.expect::<punct::Dot>();
    let member = p.expect_name(MEMBER_NAME, "projected item name");
    p.alloc(
        Mark::of(l),
        QualifiedPath {
            l,
            base,
            as_kw,
            iface,
            r,
            dot,
            member,
        },
    )
}

/// The `lends` of a clause, if the cursor is at one.
pub(crate) fn eat_lends(p: &mut Parser<'_, '_>) -> Option<Token![Lends]> {
    if at_lends_clause(p.cur) {
        p.cur.eat::<ctx::Lends>()
    } else {
        None
    }
}

impl Parse for LendsClause {
    type Head = Token![Lends];
    fn parse(p: &mut Parser<'_, '_>, kw: Self::Head) -> Id<Self> {
        let mut_kw = p.cur.eat::<ctx::Mut>();
        let l = p.expect::<punct::LBrace>();
        let entries = if l.is_ok() {
            p.sep_list(TokenKind::RBrace, lends_entry)
        } else {
            p.out.alloc_list(Vec::new())
        };
        let r = match l {
            Ok(_) => p.expect::<punct::RBrace>(),
            Err(missing) => Err(missing),
        };
        p.alloc(
            Mark::of(kw),
            LendsClause {
                kw,
                mut_kw,
                l,
                entries,
                r,
            },
        )
    }
}

fn lends_entry(p: &mut Parser<'_, '_>) -> Option<Id<LendsEntry>> {
    let mark = p.cur.mark();
    let mut_kw = if p.cur.at(TokenKind::Mut) && p.cur.nth_is_ident(1) {
        p.cur.eat::<ctx::Mut>()
    } else {
        None
    };
    let Some(head) = p.cur.eat_set::<NameToken>(Ident::KINDS) else {
        p.unexpected("borrowed place");
        return None;
    };
    let path = dotted_name(p, head, MEMBER_NAME, "field name after '.'");
    Some(p.alloc(mark, LendsEntry { mut_kw, path }))
}

/// The `throws` of a clause, if the cursor is at one.
pub(crate) fn eat_throws(p: &mut Parser<'_, '_>) -> Option<Token!["throws"]> {
    if at_throws_clause(p.cur) {
        p.cur.eat::<ctx::Throws>()
    } else {
        None
    }
}

/// `E` after a function type's `throws`: the operand is part of the type
/// being built.
fn throws_clause(p: &mut Parser<'_, '_>, kw: Token!["throws"], opts: TypeOpts) -> Id<ThrowsClause> {
    let ty = type_expr(p, opts);
    p.alloc(Mark::of(kw), ThrowsClause { kw, ty })
}

pub(crate) fn throws_clause_with(
    p: &mut Parser<'_, '_>,
    kw: Token!["throws"],
    opts: TypeOpts,
) -> Id<ThrowsClause> {
    let ty = any_type_with(p, opts);
    p.alloc(Mark::of(kw), ThrowsClause { kw, ty })
}

impl Parse for ThrowsClause {
    type Head = Token!["throws"];
    fn parse(p: &mut Parser<'_, '_>, kw: Self::Head) -> Id<Self> {
        throws_clause_with(p, kw, TypeOpts::DEFAULT)
    }
}

fn function_type_param_name(p: &mut Parser<'_, '_>) -> Option<FunctionTypeParamName> {
    let named = p.cur.at_set(crate::expr::EXPR_NAME)
        && (p.cur.nth_is(1, TokenKind::Colon)
            || (p.cur.nth_is(1, TokenKind::Question) && p.cur.nth_is(2, TokenKind::Colon)));
    if !named {
        return None;
    }
    let name = crate::items::eat_parameter_name(p)?;
    let question = p.cur.eat::<punct::Question>();
    let Some(colon) = p.cur.eat::<punct::Colon>() else {
        unreachable!("the shape was checked: a colon follows")
    };
    Some(FunctionTypeParamName {
        name,
        question,
        colon,
    })
}

fn reject_function_type_default(p: &mut Parser<'_, '_>) {
    if !p.cur.at(TokenKind::Equals) {
        return;
    }
    p.cur.skip();
    let default = p.cur.mark();
    if at_expression_start(p.cur) {
        p.discard(|p| {
            let _rejected = expr(p, Restrictions::empty());
        });
    }
    let range = p.cur.text_range(p.cur.range_from(default));
    p.error(
        "default expressions are not allowed in function types",
        range,
    );
}

fn recover_to_paren_close(p: &mut Parser<'_, '_>) {
    if p.cur.at(TokenKind::RParen) {
        return;
    }
    if let Some(idx) = p.cur.nth(0) {
        let message = format!("Unexpected '{}' in type expression", p.cur.text_of(idx));
        let range = p.cur.token_range(idx);
        p.error(message, range);
    }
    let mut paren_depth = 1u32;
    let mut bracket_depth = 0u32;
    while let Some(kind) = p.cur.kind(0) {
        match kind {
            TokenKind::LParen => paren_depth += 1,
            TokenKind::RParen => {
                paren_depth -= 1;
                if paren_depth == 0 {
                    return;
                }
            }
            TokenKind::LBracket => bracket_depth += 1,
            TokenKind::RBracket => {
                if bracket_depth == 0 {
                    return;
                }
                bracket_depth -= 1;
            }
            TokenKind::RBrace => return,
            _ => {}
        }
        p.cur.skip();
    }
}

fn skip_angle_group(cur: &mut Cursor<'_>) {
    debug_assert!(cur.at(TokenKind::Less));
    let mut depth = 0u32;
    while let Some(kind) = cur.kind(0) {
        match kind {
            TokenKind::Less => depth += 1,
            TokenKind::Greater => {
                depth -= 1;
                cur.skip();
                if depth == 0 {
                    return;
                }
                continue;
            }
            TokenKind::LParen
            | TokenKind::RParen
            | TokenKind::LBrace
            | TokenKind::RBrace
            | TokenKind::RBracket
            | TokenKind::Comma => return,
            _ => {}
        }
        cur.skip();
    }
}

/// Report every pipe in `root` that could belong to two owners.
///
/// A function type is greedy and binds looser than `|`, so `(A) -> B | C` is
/// `(A) -> (B | C)`. When the member after a pipe in a function's return or
/// `throws` operand is itself a function type, `(A) -> B | (C) -> D`, the
/// other reading is just as complete, and the user is asked to parenthesize
/// one of them. The question is answered from the finished tree: a union is
/// an operand when it is a function type's return or `throws` type; the
/// function-typed members of an operand are undelimited, so their own
/// operands belong to the same outermost function — the *owner*, whose text
/// the two groupings are rendered for. Parentheses, type arguments and
/// parameter lists start a fresh owner. Only a syntax-complete member counts:
/// an incomplete one already has its diagnostic.
fn report_ambiguous_unions(p: &mut Parser<'_, '_>, root: AnyType) {
    let mut by_owner: Vec<(Id<FunctionType>, Vec<TokenIdx>)> = Vec::new();
    collect_ambiguous_pipes(p, root, None, &mut by_owner);
    for (owner, mut pipes) in by_owner {
        pipes.sort_unstable();
        let span = p.out.node_span(owner);
        render_ambiguous_unions(p, span, &pipes);
    }
}

fn collect_ambiguous_pipes(
    p: &Parser<'_, '_>,
    ty: AnyType,
    owner: Option<Id<FunctionType>>,
    out: &mut Vec<(Id<FunctionType>, Vec<TokenIdx>)>,
) {
    match ty {
        AnyType::Tuple(id) => {
            for element in p.out.list(p.out.get(id).elements) {
                collect_ambiguous_pipes(p, element.item, None, out);
            }
        }
        AnyType::Literal(_) | AnyType::Bogus(_) => {}
        AnyType::Path(id) => {
            if let Some(args) = p.out.get(id).args {
                for arg in p.out.list(p.out.get(args).args) {
                    match arg.item {
                        AnyTypeArg::Type(ty) => collect_ambiguous_pipes(p, ty, None, out),
                        AnyTypeArg::Binding(binding) => {
                            if let Ok(ty) = p.out.get(binding).ty {
                                collect_ambiguous_pipes(p, ty, None, out);
                            }
                        }
                        AnyTypeArg::Bogus(_) => {}
                    }
                }
            }
        }
        AnyType::Paren(id) => {
            if let Ok(inner) = p.out.get(id).inner {
                collect_ambiguous_pipes(p, inner, None, out);
            }
        }
        AnyType::Qualified(id) => {
            let projection = p.out.get(id);
            collect_ambiguous_pipes(p, projection.base, None, out);
            if let Ok(iface) = projection.iface {
                collect_ambiguous_pipes(p, iface, None, out);
            }
        }
        AnyType::Optional(id) => collect_ambiguous_pipes(p, p.out.get(id).inner, owner, out),
        AnyType::Array(id) => collect_ambiguous_pipes(p, p.out.get(id).inner, owner, out),
        AnyType::Union(id) => {
            let union = *p.out.get(id);
            collect_ambiguous_pipes(p, union.first, owner, out);
            for arm in p.out.list(union.arms.as_list()) {
                if let Ok(ty) = arm.ty {
                    collect_ambiguous_pipes(p, ty, owner, out);
                }
            }
        }
        AnyType::Function(id) => {
            let function = *p.out.get(id);
            for param in p.out.list(function.params) {
                if let Ok(ty) = p.out.get(param.item).ty {
                    collect_ambiguous_pipes(p, ty, None, out);
                }
            }
            let owner = owner.unwrap_or(id);
            if let Ok(ret) = function.ret {
                collect_operand_pipes(p, ret, owner, out);
            }
            if let Some(throws) = function.throws
                && let Ok(ty) = p.out.get(throws).ty
            {
                collect_operand_pipes(p, ty, owner, out);
            }
        }
    }
}

fn collect_operand_pipes(
    p: &Parser<'_, '_>,
    operand: AnyType,
    owner: Id<FunctionType>,
    out: &mut Vec<(Id<FunctionType>, Vec<TokenIdx>)>,
) {
    if let AnyType::Union(id) = operand {
        for arm in p.out.list(p.out.get(id).arms.as_list()) {
            if let Ok(ty) = arm.ty
                && is_function_shaped(p, ty)
                && is_complete(p, ty)
            {
                match out.iter_mut().find(|(candidate, _)| *candidate == owner) {
                    Some((_, pipes)) => pipes.push(arm.pipe.idx),
                    None => out.push((owner, vec![arm.pipe.idx])),
                }
            }
        }
    }
    collect_ambiguous_pipes(p, operand, Some(owner), out);
}

fn is_function_shaped(p: &Parser<'_, '_>, mut ty: AnyType) -> bool {
    loop {
        ty = match ty {
            AnyType::Function(_) => return true,
            AnyType::Optional(id) => p.out.get(id).inner,
            AnyType::Array(id) => p.out.get(id).inner,
            AnyType::Paren(id) => match p.out.get(id).inner {
                Ok(inner) => inner,
                Err(_) => return false,
            },
            AnyType::Tuple(_)
            | AnyType::Path(_)
            | AnyType::Literal(_)
            | AnyType::Union(_)
            | AnyType::Qualified(_)
            | AnyType::Bogus(_) => return false,
        };
    }
}

fn is_complete(p: &Parser<'_, '_>, ty: AnyType) -> bool {
    baml_syntax::complete::check(p.out.arenas(), ty.node_id()).is_ok()
}

fn render_ambiguous_unions(p: &mut Parser<'_, '_>, span: TokenRange, pipes: &[TokenIdx]) {
    let cur = &p.cur;
    let range = cur.sig_range(span);
    let idx = |i: usize| {
        cur.sig(i)
            .unwrap_or_else(|| unreachable!("`span` is consumed tokens"))
    };
    let sig: Vec<SigToken<'_>> = range
        .clone()
        .map(|i| SigToken {
            kind: cur
                .kind_at_sig(i)
                .unwrap_or_else(|| unreachable!("consumed token")),
            text: cur.text_of(idx(i)),
            space_before: i > range.start && idx(i - 1).0 + 1 != idx(i).0,
        })
        .collect();
    let pipe_positions: Vec<usize> = pipes
        .iter()
        .map(|&pipe| cur.sig_index(pipe) - range.start)
        .collect();
    let groupings = function_union::groupings(&sig, &pipe_positions);
    let errors: Vec<ParseError> = pipes
        .iter()
        .zip(groupings)
        .map(|(&pipe, groupings)| ParseError::AmbiguousUnion {
            range: cur.token_range(pipe),
            groupings: groupings.map(Vec::from).unwrap_or_default(),
        })
        .collect();
    for error in errors {
        p.out.report(error);
    }
}
