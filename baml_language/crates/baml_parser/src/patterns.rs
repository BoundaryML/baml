//! Patterns: bindings, wildcards, class and array destructures, types as
//! patterns, and `|` alternatives. The `own` of a binding statement is the
//! statement's; a pattern carries one only where it introduces the binding
//! itself (`match x { own y => … }`).

use baml_syntax::{
    Token,
    nodes::{
        AnyArrayPatternElement, AnyPattern, ArrayPattern, BindingPattern, DestructurePattern,
        FieldPattern, ParenPattern, PatternArm, PatternAscription, RestPattern, TuplePattern,
        TypeAscription, TypePattern, UnionPattern, WildcardPattern,
    },
    token::{
        Ident, KindSet, TokenKind, TokenSet as _, ctx, punct,
        sets::{LiteralExprToken, NameToken, StringToken},
    },
    tree::{AnyNodeId, Id, Missing, SepItem},
};
use baml_words::OWN;

use crate::{
    cursor::{Cursor, Mark},
    expr::{Restrictions, at_statement_start},
    lookahead::{
        at_binding_pattern, destructure_brace, looks_like_function_type_paren,
        looks_like_paren_type_suffix, looks_like_qualified_projection,
    },
    parser::Parser,
    stmts::eat_binding_word,
    types::{any_type, path_type, reject_unmatched_greater, type_operand},
};

const NUMBER: KindSet = KindSet::new(&[TokenKind::Bigint, TokenKind::Integer, TokenKind::Float]);

const PATTERN_START: KindSet =
    Ident::KINDS
        .union(StringToken::KINDS)
        .union(NUMBER)
        .union(KindSet::new(&[
            TokenKind::Minus,
            TokenKind::LParen,
            TokenKind::LBracket,
            TokenKind::Less,
        ]));

pub(crate) fn at_pattern_start(cur: Cursor<'_>) -> bool {
    cur.at_set(PATTERN_START) || at_binding_pattern(cur)
}

/// What a bare word in a pattern is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BareWord {
    /// A type to check: `Circle => …`.
    Type,
    /// A name to bind, because `own` is in front of the whole pattern:
    /// `own (a, b)`, `own C { a, b: c }`. A type is written after a colon there:
    /// `own (a, _: int)`.
    Name,
}

pub(crate) fn pattern(p: &mut Parser<'_, '_>, r: Restrictions) -> Result<AnyPattern, Missing> {
    alternatives(p, r, BareWord::Type)
}

fn alternatives(
    p: &mut Parser<'_, '_>,
    r: Restrictions,
    word: BareWord,
) -> Result<AnyPattern, Missing> {
    p.enter_nesting("a pattern")?;
    let introduced = at_binding_pattern(p.cur);
    let first = atom(p, r, word);
    // The word in front covers the other alternatives too.
    let word = if introduced { BareWord::Name } else { word };
    let result = first.map(|first| union_rest(p, first, r, word));
    p.leave_nesting();
    result
}

pub(crate) fn pattern_after_introducer(
    p: &mut Parser<'_, '_>,
    r: Restrictions,
) -> Result<AnyPattern, Missing> {
    let first = introduced(p, None, r)?;
    Ok(union_rest(p, first, r, BareWord::Name))
}

fn union_rest(
    p: &mut Parser<'_, '_>,
    first: AnyPattern,
    r: Restrictions,
    word: BareWord,
) -> AnyPattern {
    let mut arms = Vec::new();
    while let Some(pipe) = p.cur.eat::<punct::Pipe>() {
        let pattern = atom(p, r, word);
        let ended = pattern.is_err();
        arms.push(PatternArm { pipe, pattern });
        if ended {
            break;
        }
    }
    let mut arms = arms.into_iter();
    let Some(first_arm) = arms.next() else {
        return first;
    };
    let mark = p.mark_of_any(&first);
    let arms = p.out.alloc_list1(first_arm, arms.collect());
    AnyPattern::Union(p.alloc(mark, UnionPattern { first, arms }))
}

fn atom(p: &mut Parser<'_, '_>, r: Restrictions, word: BareWord) -> Result<AnyPattern, Missing> {
    let mark = p.cur.mark();
    if at_binding_pattern(p.cur) {
        if word == BareWord::Name {
            p.error_here(format!(
                "the `{OWN}` in front of the whole pattern already covers this name"
            ));
        }
        if let Some(introducer) = eat_binding_word(p) {
            return introduced(p, Some(introducer), r);
        }
    }
    if p.cur.at(TokenKind::LParen) {
        if looks_like_qualified_projection(p.cur) || looks_like_function_type_paren(p.cur) {
            let ty = type_operand(p)?;
            return Ok(AnyPattern::Type(p.alloc(mark, TypePattern { ty })));
        }
        if looks_like_paren_type_suffix(p.cur) {
            let ty = any_type(p)?;
            return Ok(AnyPattern::Type(p.alloc(mark, TypePattern { ty })));
        }
    }
    if let Some(l) = p.cur.eat::<punct::LParen>() {
        return Ok(paren_or_tuple(p, None, l, word));
    }
    if let Some(l) = p.cur.eat::<punct::LBracket>() {
        return Ok(AnyPattern::Array(array_pattern(p, None, l, word)));
    }
    if let Some(underscore) = p.cur.eat::<ctx::Underscore>() {
        return Ok(wildcard(p, None, underscore, r, word));
    }
    if p.cur.at_ident()
        && let Some(open) = destructure_brace(p.cur)
        && brace_allowed(p.cur, open, r)
        && let Some(head) = p.cur.eat_set::<NameToken>(Ident::KINDS)
    {
        return Ok(destructure(p, mark, None, head, word));
    }
    if word == BareWord::Name
        && p.cur.at_ident()
        && !p.cur.at_set(LiteralExprToken::KINDS)
        && !p.cur.nth_is(1, TokenKind::Dot)
        && !p.cur.nth_is(1, TokenKind::Less)
        && let Some(name) = p.cur.eat_set::<NameToken>(Ident::KINDS)
    {
        return Ok(binding(p, mark, None, name, r));
    }
    if p.cur.at_set(PATTERN_START) {
        let ty = type_operand(p)?;
        return Ok(AnyPattern::Type(p.alloc(mark, TypePattern { ty })));
    }
    Err(p.missing("pattern"))
}

/// `( … )` after its `(`: one pattern, or a tuple of them.
fn paren_or_tuple(
    p: &mut Parser<'_, '_>,
    introducer: Option<Token![BindingWord]>,
    l: Token!["("],
    word: BareWord,
) -> AnyPattern {
    let mark = introducer.map_or(Mark::of(l), Mark::of);
    let inner = alternatives(p, Restrictions::empty(), word);
    let Some(sep) = p.cur.eat::<punct::Comma>() else {
        let r = p.expect::<punct::RParen>();
        return AnyPattern::Paren(p.alloc(
            mark,
            ParenPattern {
                introducer,
                l,
                inner,
                r,
            },
        ));
    };
    let mut elements = Vec::new();
    if let Ok(item) = inner {
        elements.push(SepItem {
            item,
            sep: Some(sep),
        });
    }
    while !p.cur.at(TokenKind::RParen) && !p.cur.at_end() {
        let Ok(item) = alternatives(p, Restrictions::empty(), word) else {
            break;
        };
        let sep = p.cur.eat::<punct::Comma>();
        elements.push(SepItem { item, sep });
        if sep.is_none() {
            break;
        }
    }
    let elements = p.out.alloc_list(elements);
    let r = p.expect::<punct::RParen>();
    AnyPattern::Tuple(p.alloc(
        mark,
        TuplePattern {
            introducer,
            l,
            elements,
            r,
        },
    ))
}

/// Whether a destructure's `{` at significant index `open` may be taken
/// here: always, unless a `{` after the pattern is the enclosing
/// construct's body (`if x is Class {`), when only a `{` whose match is
/// followed by the body's own `{` or an expression continuation is.
fn brace_allowed(cur: Cursor<'_>, open: usize, r: Restrictions) -> bool {
    !r.contains(Restrictions::BRACE_IS_BODY)
        || crate::lookahead::brace_literal_before_body(cur, open)
}

/// What `own` binds, after it: of a statement (`introducer` is the
/// statement's, so `None`) or of a pattern.
fn introduced(
    p: &mut Parser<'_, '_>,
    introducer: Option<Token![BindingWord]>,
    r: Restrictions,
) -> Result<AnyPattern, Missing> {
    let mark = introducer.map_or_else(|| p.cur.mark(), Mark::of);
    if let Some(l) = p.cur.eat::<punct::LParen>() {
        return Ok(paren_or_tuple(p, introducer, l, BareWord::Name));
    }
    if let Some(l) = p.cur.eat::<punct::LBracket>() {
        return Ok(AnyPattern::Array(array_pattern(
            p,
            introducer,
            l,
            BareWord::Name,
        )));
    }
    if let Some(underscore) = p.cur.eat::<ctx::Underscore>() {
        return Ok(wildcard(p, introducer, underscore, r, BareWord::Name));
    }
    let destructures = p.cur.at_ident()
        && destructure_brace(p.cur).is_some_and(|open| brace_allowed(p.cur, open, r));
    if p.cur.at_set(LiteralExprToken::KINDS) {
        p.error_here("a value cannot be a binding's name");
    }
    let Some(head) = p.cur.eat_set::<NameToken>(Ident::KINDS) else {
        return Err(p.missing(format!("identifier after '{OWN}'")));
    };
    if destructures {
        return Ok(destructure(p, mark, introducer, head, BareWord::Name));
    }
    Ok(binding(p, mark, introducer, head, r))
}

fn binding(
    p: &mut Parser<'_, '_>,
    mark: Mark,
    introducer: Option<Token![BindingWord]>,
    name: Token![NameToken],
    r: Restrictions,
) -> AnyPattern {
    let name = p.name(name);
    let ascription = ascription(p, r);
    AnyPattern::Binding(p.alloc(
        mark,
        BindingPattern {
            introducer,
            name,
            ascription,
        },
    ))
}

/// `_`, and the type to check after it under an `own`.
fn wildcard(
    p: &mut Parser<'_, '_>,
    introducer: Option<Token![BindingWord]>,
    underscore: Token!["_"],
    r: Restrictions,
    word: BareWord,
) -> AnyPattern {
    let ascription = (word == BareWord::Name).then(|| ascription(p, r)).flatten();
    AnyPattern::Wildcard(p.alloc(
        introducer.map_or(Mark::of(underscore), Mark::of),
        WildcardPattern {
            introducer,
            underscore,
            ascription,
        },
    ))
}

fn ascription(p: &mut Parser<'_, '_>, r: Restrictions) -> Option<PatternAscription> {
    let colon = p.cur.eat::<punct::Colon>()?;
    let pattern = pattern(p, r);
    Some(PatternAscription { colon, pattern })
}

fn destructure(
    p: &mut Parser<'_, '_>,
    mark: Mark,
    introducer: Option<Token![BindingWord]>,
    head: Token![NameToken],
    word: BareWord,
) -> AnyPattern {
    let path = path_type(p, head);
    let Some(l) = p.cur.eat::<punct::LBrace>() else {
        let ty = baml_syntax::nodes::AnyType::Path(path);
        return AnyPattern::Type(p.alloc(mark, TypePattern { ty }));
    };
    let fields = p.members(TokenKind::RBrace, at_statement_start, Ident::KINDS, |p| {
        let range = p.cur.error_range();
        let Some(name) = p.eat_name(Ident::KINDS) else {
            p.unexpected("field name");
            return None;
        };
        let sub = p.cur.eat::<punct::Colon>().map(|colon| {
            let pattern = alternatives(p, Restrictions::empty(), word);
            PatternAscription { colon, pattern }
        });
        if sub.is_none() && word == BareWord::Type {
            p.error(
                format!(
                    "this names a new variable, so it needs an `{OWN}`: write it in front of the class"
                ),
                range,
            );
        }
        let item = p.alloc(p.mark_of(AnyNodeId::of(name)), FieldPattern { name, sub });
        let sep = p.cur.eat::<punct::Comma>();
        let missing_sep = sep.is_none().then_some("',' or '}' after field pattern");
        Some((SepItem { item, sep }, missing_sep))
    });
    let fields = p.out.alloc_list(fields);
    let r = p.expect::<punct::RBrace>();
    AnyPattern::Destructure(p.alloc(
        mark,
        DestructurePattern {
            introducer,
            path,
            l,
            fields,
            r,
        },
    ))
}

fn array_pattern(
    p: &mut Parser<'_, '_>,
    introducer: Option<Token![BindingWord]>,
    l: Token!["["],
    word: BareWord,
) -> Id<ArrayPattern> {
    let mut seen_rest = false;
    let elements = p.members(
        TokenKind::RBracket,
        |_| false,
        KindSet::EMPTY,
        |p| {
            let element = if let Some(dots) = p.cur.eat::<punct::DotDot>() {
                if seen_rest {
                    p.unexpected("only one '..' rest pattern is allowed in an array pattern");
                }
                seen_rest = true;
                let pattern = (!p.cur.at(TokenKind::Comma)
                    && !p.cur.at(TokenKind::RBracket)
                    && !p.cur.at_end())
                .then(|| alternatives(p, Restrictions::empty(), word).ok())
                .flatten();
                AnyArrayPatternElement::Rest(p.alloc(Mark::of(dots), RestPattern { dots, pattern }))
            } else if at_pattern_start(p.cur) {
                AnyArrayPatternElement::Pattern(alternatives(p, Restrictions::empty(), word).ok()?)
            } else {
                p.unexpected("pattern");
                return None;
            };
            let sep = p.cur.eat::<punct::Comma>();
            let missing_sep = sep
                .is_none()
                .then_some("',' or ']' after array pattern element");
            Some((SepItem { item: element, sep }, missing_sep))
        },
    );
    let elements = p.out.alloc_list(elements);
    let r = p.expect::<punct::RBracket>();
    let ascription = p.cur.eat::<punct::Colon>().map(|colon| {
        let ty = any_type(p);
        reject_unmatched_greater(p);
        p.alloc(
            Mark::of(colon),
            TypeAscription {
                colon: Ok(colon),
                ty,
            },
        )
    });
    p.alloc(
        introducer.map_or(Mark::of(l), Mark::of),
        ArrayPattern {
            introducer,
            l,
            elements,
            r,
            ascription,
        },
    )
}
