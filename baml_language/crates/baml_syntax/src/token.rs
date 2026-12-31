//! Tokens: the lossless substrate every node refers into.
//!
//! [`TokenKind`] is written once, below, as a Logos token enum. Its
//! `#[token]`/`#[regex]` attributes drive the lexer ([`crate::lexer`]), and
//! `#[derive(TokenTable)]` reads the same attributes to produce everything
//! else: `TokenKind::ALL`, the group predicates, `describe()`, the `Token<K>`
//! marker types in [`trivia`]/[`kw`]/[`ctx`]/[`punct`]/[`lit`], and the
//! [`Token!`](crate::Token)/[`TokenKind!`](crate::TokenKind) macros.

use std::marker::PhantomData;

use logos::Logos;
use text_size::{TextRange, TextSize};

use crate::{
    TokenTable,
    lexer::{block_comment, hash, line_comment, quoted_body},
};

/// The kind of a token. Every byte of a file belongs to exactly one token;
/// trivia (whitespace, newlines, comments) are tokens too.
///
/// The lexer reports nothing: what it could not lex is in the kinds. Text no
/// pattern matched is [`Error`](Self::Error); a delimited literal with no
/// closer is its `Unclosed*` kind (the body still runs as far as the literal
/// would); an unclosed template simply has no `BacktickEnd`. The parser turns
/// those into diagnostics, so there is one source of diagnostics.
///
/// Kinds without a pattern are produced by a callback or the lexer's driver
/// rather than a match: the `//` comment kinds (one rule classifies them), the
/// `#[word(…)]` keywords (spelled by a constant of `baml_words`), the
/// template-text kinds, [`Error`](Self::Error) and the `Unclosed*` kinds.
/// `Default` is `Error`, which Logos requires of its error value: a failed
/// match yields it, so every lexer step yields a kind.
#[derive(Logos, TokenTable, Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[logos(error = TokenKind)]
#[repr(u8)]
pub enum TokenKind {
    #[group(trivia)]
    #[describe = "whitespace"]
    #[regex(r"[ \t\u{feff}]+")]
    Whitespace,
    #[group(trivia)]
    #[describe = "newline"]
    #[regex(r"\r?\n")]
    Newline,
    #[group(trivia)]
    #[describe = "`//` comment"]
    #[token("//", line_comment)]
    LineComment,
    #[group(doc)]
    #[describe = "`///` doc comment"]
    DocComment,
    #[group(doc)]
    #[describe = "`//baml:` or `//rust:` directive"]
    DirectiveComment,
    #[group(trivia)]
    #[describe = "`/* */` comment"]
    #[token("/*", block_comment)]
    BlockComment,
    #[group(trivia)]
    #[describe = "unclosed `/*` comment"]
    UnclosedBlockComment,

    #[group(keyword)]
    #[token("class")]
    Class,
    #[group(keyword)]
    #[token("enum")]
    Enum,
    #[group(keyword)]
    #[token("interface")]
    Interface,
    #[group(keyword)]
    #[token("implement")]
    Implement,
    #[group(keyword)]
    #[token("extends")]
    Extends,
    #[group(keyword)]
    #[token("requires")]
    Requires,
    #[group(keyword)]
    #[token("function")]
    Function,
    #[group(keyword)]
    #[token("test")]
    Test,
    #[group(keyword)]
    #[token("testset")]
    Testset,
    #[group(keyword)]
    #[token("if")]
    If,
    #[group(keyword)]
    #[token("else")]
    Else,
    #[group(keyword)]
    #[token("for")]
    For,
    #[group(keyword)]
    #[token("while")]
    While,
    /// Not a BAML word: read as the start of a binding, and reported.
    #[group(keyword)]
    #[token("let")]
    Let,
    #[group(keyword)]
    #[token("in")]
    In,
    #[group(keyword)]
    #[token("break")]
    Break,
    #[group(keyword)]
    #[token("continue")]
    Continue,
    #[group(keyword)]
    #[token("return")]
    Return,
    #[group(keyword)]
    #[token("throw")]
    Throw,
    #[group(keyword)]
    #[token("match")]
    Match,
    #[group(keyword)]
    #[token("catch")]
    Catch,
    #[group(keyword)]
    #[token("catch_all")]
    CatchAll,
    #[group(keyword)]
    #[token("spawn")]
    Spawn,
    #[group(keyword)]
    #[token("await")]
    Await,
    #[group(keyword)]
    #[token("defer")]
    Defer,
    #[group(keyword)]
    #[token("is")]
    Is,
    #[group(keyword)]
    #[token("__FILE__")]
    SiteFile,
    #[group(keyword)]
    #[token("__LINE__")]
    SiteLine,
    #[group(keyword)]
    #[token("__COLUMN__")]
    SiteColumn,
    #[group(keyword)]
    #[token("__FUNCTION__")]
    SiteFunction,
    #[group(keyword)]
    #[token("__PACKAGE_NAME__")]
    SitePackageName,

    /// Opens an implementation only before the interface it implements; see
    /// the parser's `at_implements_head`.
    #[group(contextual)]
    #[token("implements")]
    Implements,
    /// Opens a clause only after a return type. Never the first name of a type.
    #[group(contextual)]
    #[token("throws")]
    Throws,
    #[group(contextual)]
    #[token("type")]
    Type,
    #[group(contextual)]
    #[token("with")]
    With,
    #[group(contextual)]
    #[token("as")]
    As,
    #[group(contextual)]
    #[token("upcast")]
    Upcast,
    #[group(contextual)]
    #[token("true")]
    True,
    #[group(contextual)]
    #[token("false")]
    False,
    #[group(contextual)]
    #[token("null")]
    Null,
    #[group(contextual)]
    #[token("endfor")]
    Endfor,
    #[group(contextual)]
    #[token("endif")]
    Endif,
    #[group(contextual)]
    #[token("map")]
    Map,
    #[group(contextual)]
    #[token("env")]
    Env,
    #[group(contextual)]
    #[token("self")]
    SelfValue,
    /// Spelled by a one-character word, so it needs an explicit edge over
    /// the `Word` regex (longer keywords win on length alone).
    #[group(contextual)]
    #[token("_", priority = 3)]
    Underscore,
    #[group(contextual)]
    #[token("catch_all_panics")]
    CatchAllPanics,
    #[group(contextual)]
    #[token("rust")]
    Rust,
    #[group(contextual)]
    #[token("builtin")]
    Builtin,
    #[group(contextual)]
    #[token("default")]
    Default,
    #[group(contextual)]
    #[token("inline")]
    Inline,
    /// `macro function`: a function that runs while compiling.
    #[group(contextual)]
    #[token("macro")]
    Macro,
    /// `quote { … }`: code as a value. A name before anything but a `{`.
    #[group(contextual)]
    #[token("quote")]
    Quote,
    /// `scope { … }`: a block that waits for its tasks. A name before anything
    /// but a `{`.
    #[group(contextual)]
    #[word(baml_words::SCOPE)]
    Scope,
    #[group(contextual)]
    #[word(baml_words::OWN)]
    Own,
    #[group(contextual)]
    #[word(baml_words::BORROW)]
    Borrow,
    #[group(contextual)]
    #[word(baml_words::MUT)]
    Mut,
    #[group(contextual)]
    #[word(baml_words::LENDS)]
    Lends,
    #[group(contextual)]
    #[word(baml_words::LEND)]
    Lend,
    #[group(contextual)]
    #[word(baml_words::LAST)]
    Last,
    #[group(contextual)]
    #[word(baml_words::GLOBAL)]
    Global,
    #[group(contextual)]
    #[word(baml_words::GLOBAL_SPAWN)]
    GlobalSpawn,
    #[group(contextual)]
    #[word(baml_words::BINDING_LIFETIME)]
    BindingLifetime,
    #[group(contextual)]
    #[word(baml_words::DROP)]
    Drop,
    #[group(contextual)]
    #[word(baml_words::ONCE)]
    Once,

    #[group(punct)]
    #[token("{")]
    LBrace,
    #[group(punct)]
    #[token("}")]
    RBrace,
    #[group(punct)]
    #[token("(")]
    LParen,
    #[group(punct)]
    #[token(")")]
    RParen,
    #[group(punct)]
    #[token("[")]
    LBracket,
    #[group(punct)]
    #[token("]")]
    RBracket,
    #[group(punct)]
    #[token("::")]
    DoubleColon,
    #[group(punct)]
    #[token(":")]
    Colon,
    #[group(punct)]
    #[token(",")]
    Comma,
    #[group(punct)]
    #[token(";")]
    Semicolon,
    #[group(punct)]
    #[token("...")]
    DotDotDot,
    #[group(punct)]
    #[token("..")]
    DotDot,
    #[group(punct)]
    #[token(".")]
    Dot,
    #[group(punct)]
    #[token("$")]
    Dollar,
    #[group(punct)]
    #[spelling = "${"]
    DollarLBrace,
    #[group(punct)]
    #[token("->")]
    Arrow,
    #[group(punct)]
    #[token("=>")]
    FatArrow,
    #[group(punct)]
    #[token("@")]
    At,
    #[group(punct)]
    #[token("|")]
    Pipe,
    #[group(punct)]
    #[token("?.")]
    QuestionDot,
    #[group(punct)]
    #[token("?")]
    Question,
    #[group(punct)]
    #[token("<<=")]
    LessLessEquals,
    #[group(punct)]
    #[token("+=")]
    PlusEquals,
    #[group(punct)]
    #[token("-=")]
    MinusEquals,
    #[group(punct)]
    #[token("*=")]
    StarEquals,
    #[group(punct)]
    #[token("/=")]
    SlashEquals,
    #[group(punct)]
    #[token("%=")]
    PercentEquals,
    #[group(punct)]
    #[token("&=")]
    AndEquals,
    #[group(punct)]
    #[token("|=")]
    PipeEquals,
    #[group(punct)]
    #[token("^=")]
    CaretEquals,
    #[group(punct)]
    #[token("=")]
    Equals,
    #[group(punct)]
    #[token("==")]
    EqualsEquals,
    #[group(punct)]
    #[token("!=")]
    NotEquals,
    #[group(punct)]
    #[token("<=")]
    LessEquals,
    #[group(punct)]
    #[token("<<")]
    LessLess,
    #[group(punct)]
    #[token("<")]
    Less,
    #[group(punct)]
    #[token(">")]
    Greater,
    #[group(punct)]
    #[token("&&")]
    AndAnd,
    #[group(punct)]
    #[token("||")]
    OrOr,
    #[group(punct)]
    #[token("!")]
    Not,
    #[group(punct)]
    #[token("&")]
    And,
    #[group(punct)]
    #[token("^")]
    Caret,
    #[group(punct)]
    #[token("~")]
    Tilde,
    #[group(punct)]
    #[token("+")]
    Plus,
    #[group(punct)]
    #[token("-")]
    Minus,
    #[group(punct)]
    #[token("*")]
    Star,
    #[group(punct)]
    #[token("/")]
    Slash,
    #[group(punct)]
    #[token("%")]
    Percent,
    #[group(punct)]
    #[token("\\")]
    Backslash,

    /// `name`, `$name`, `Foo$bar`; never ends in `$`. The parser refuses a
    /// name with a `$` other than `$trace`. A `-` is never part
    /// of a name: `a-b` is a subtraction.
    #[group(literal)]
    #[describe = "identifier"]
    #[regex(r"\$[a-zA-Z_][a-zA-Z0-9_]*")]
    #[regex(r"[a-zA-Z_][a-zA-Z0-9_]*(\$[a-zA-Z_][a-zA-Z0-9_]*)*")]
    Word,
    /// Decimal, hex, octal or binary. The prefixed forms over-accept so a
    /// malformed literal stays one token; validation reports it precisely.
    #[group(literal)]
    #[describe = "integer literal"]
    #[regex(r"[0-9][0-9_]*")]
    #[regex(r"0[xX][0-9a-fA-F_]*")]
    #[regex(r"0[oO][0-9_]*")]
    #[regex(r"0[bB][0-9_]*")]
    Integer,
    #[group(literal)]
    #[describe = "float literal"]
    #[regex(r"[0-9][0-9_]*\.[0-9][0-9_]*")]
    #[regex(r"[0-9][0-9_]*(\.[0-9][0-9_]*)?[eE][+-]?[0-9][0-9_]*")]
    Float,
    #[group(literal)]
    #[describe = "bigint literal"]
    #[regex(r"[0-9][0-9_]*n")]
    #[regex(r"0[xX][0-9a-fA-F_]*n")]
    #[regex(r"0[oO][0-9_]*n")]
    #[regex(r"0[bB][0-9_]*n")]
    Bigint,
    #[group(literal)]
    #[describe = "string literal"]
    #[token("\"", quoted_body)]
    String,
    #[group(literal)]
    #[describe = "raw string literal"]
    #[token("r\"", quoted_body)]
    RawString,
    #[group(literal)]
    #[describe = "byte string literal"]
    #[token("b\"", quoted_body)]
    ByteString,
    #[group(literal)]
    #[describe = "opening backtick"]
    #[regex("`+")]
    BacktickStart,
    #[group(literal)]
    #[describe = "template text"]
    TemplateChunk,
    #[group(literal)]
    #[describe = "closing backtick"]
    BacktickEnd,

    /// The `#` of a `#[macro]`: one that does not open a `#!` line. It is one
    /// token, so the blanks after it stay trivia and a newline is still seen.
    #[group(punct)]
    #[token("#", hash)]
    Hash,

    #[group(invalid)]
    #[describe = "unclosed string literal"]
    UnclosedString,
    #[group(invalid)]
    #[describe = "unclosed raw string literal"]
    UnclosedRawString,
    #[group(invalid)]
    #[describe = "unclosed byte string literal"]
    UnclosedByteString,
    #[default]
    #[group(invalid)]
    #[describe = "unrecognised character"]
    Error,
}

pub trait TokenType: Copy + 'static {
    const KIND: TokenKind;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KindSet {
    bits: [u64; Self::WORDS],
}

const _: () = assert!(TokenKind::ALL.len() <= KindSet::WORDS * 64);
const _: () = {
    let mut i = 0;
    while i < TokenKind::ALL.len() {
        assert!(
            TokenKind::ALL[i] as usize == i,
            "`TokenKind::ALL` is in declaration order"
        );
        i += 1;
    }
};

impl KindSet {
    const WORDS: usize = 3;
    pub const EMPTY: Self = Self {
        bits: [0; Self::WORDS],
    };

    pub const fn new(kinds: &[TokenKind]) -> Self {
        let mut set = Self::EMPTY;
        let mut i = 0;
        while i < kinds.len() {
            set = set.insert(kinds[i]);
            i += 1;
        }
        set
    }

    pub const fn single(kind: TokenKind) -> Self {
        Self::EMPTY.insert(kind)
    }

    #[must_use]
    pub const fn insert(mut self, kind: TokenKind) -> Self {
        let bit = kind as usize;
        self.bits[bit / 64] |= 1 << (bit % 64);
        self
    }

    #[must_use]
    pub const fn union(mut self, other: Self) -> Self {
        let mut i = 0;
        while i < Self::WORDS {
            self.bits[i] |= other.bits[i];
            i += 1;
        }
        self
    }

    pub const fn contains(self, kind: TokenKind) -> bool {
        let bit = kind as usize;
        self.bits[bit / 64] & (1 << (bit % 64)) != 0
    }

    pub const fn is_subset(self, other: Self) -> bool {
        let mut i = 0;
        while i < Self::WORDS {
            if self.bits[i] & !other.bits[i] != 0 {
                return false;
            }
            i += 1;
        }
        true
    }

    pub const CONTEXTUAL_KEYWORDS: Self = {
        let mut set = Self::EMPTY;
        let mut i = 0;
        while i < TokenKind::ALL.len() {
            if TokenKind::ALL[i].is_contextual_keyword() {
                set = set.insert(TokenKind::ALL[i]);
            }
            i += 1;
        }
        set
    };
}

pub trait TokenSet: Copy + 'static {
    const KINDS: KindSet;
}

impl<K: TokenType> TokenSet for K {
    const KINDS: KindSet = KindSet::single(K::KIND);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Ident;
impl TokenSet for Ident {
    const KINDS: KindSet = KindSet::CONTEXTUAL_KEYWORDS.insert(TokenKind::Word);
}

macro_rules! token_set {
    ($($(#[$meta:meta])* $name:ident = $($kind:ident)|+;)*) => {
        $(
            $(#[$meta])*
            #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
            pub struct $name;
            impl super::TokenSet for $name {
                const KINDS: super::KindSet = super::KindSet::new(&[$(super::TokenKind::$kind),+]);
            }
        )*
    };
}

pub mod sets {
    use super::{Ident, KindSet, TokenKind, TokenSet};

    token_set! {
        MemberSep = Comma | Semicolon;
        /// The word that starts a binding, or `Let` where someone wrote `own`.
        BindingWord = Own | Borrow | Global | Let;
        /// In front of a value that a call or a literal changes or takes, of a
        /// place in a closure's list or a `lends` clause, or of a parameter in a
        /// function type.
        HoldWord = Mut | Own;
        /// In front of a parameter. `last` is only for `self`.
        ParamWord = Mut | Own | Last;
        /// In front of a function type: who may call it.
        CallWord = Mut | Once;
        AnyArrow = Arrow | FatArrow;
        ImplementsKw = Implements | Implement;
        FunctionModifier = Rust | Builtin;
        TestKw = Test | Testset;
        CatchKw = Catch | CatchAll | CatchAllPanics;
        LiteralExprToken = Integer | Float | Bigint | True | False | Null;
        SiteToken = SiteFile | SiteLine | SiteColumn | SiteFunction | SitePackageName;
        StringToken = String | RawString | ByteString
            | UnclosedString | UnclosedRawString | UnclosedByteString;
        LiteralTypeToken = Integer | Float | Bigint | True | False | String | RawString | ByteString
            | UnclosedString | UnclosedRawString | UnclosedByteString;
        MemberDot = Dot | Dollar;
        TupleDot = Dot | QuestionDot;
        EndTagKw = Endfor | Endif;
        DocToken = DocComment | DirectiveComment;
        CommentToken = LineComment | BlockComment | UnclosedBlockComment | DocComment
            | DirectiveComment;
    }

    /// Any token that may name something: a word, a contextual keyword, or a
    /// reserved word the grammar accepts as a name in some position (`class`
    /// as a path segment, for example). Which positions accept which
    /// is the parser's decision; the tree records the token it accepted.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub struct NameToken;
    impl TokenSet for NameToken {
        const KINDS: KindSet = Ident::KINDS.union(KindSet::new(&[
            TokenKind::Class,
            TokenKind::Enum,
            TokenKind::Function,
            TokenKind::Interface,
            TokenKind::Implement,
            TokenKind::Extends,
            TokenKind::Requires,
            TokenKind::Spawn,
            TokenKind::Await,
        ]));
    }
}

pub mod by_name {
    pub use super::{Ident, doc::*, lit::*, sets::*, word::*};
    pub use crate::ops::UnaryOpToken;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TokenIdx(pub u32);

impl TokenIdx {
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

pub struct Token<S: TokenSet> {
    pub idx: TokenIdx,
    set: PhantomData<fn() -> S>,
}

impl<S: TokenSet> Token<S> {
    pub fn new(idx: TokenIdx, kind: TokenKind) -> Self {
        debug_assert!(
            S::KINDS.contains(kind),
            "token {idx:?} of kind {kind:?} is not in this set"
        );
        Self {
            idx,
            set: PhantomData,
        }
    }

    pub fn widen<T: TokenSet>(self) -> Token<T> {
        const {
            assert!(
                S::KINDS.is_subset(T::KINDS),
                "a token is widened only to a superset of its kinds"
            );
        }
        Token {
            idx: self.idx,
            set: PhantomData,
        }
    }
}

#[expect(
    clippy::expl_impl_clone_on_copy,
    reason = "deriving would add an `S: Clone` bound the token index does not need"
)]
impl<S: TokenSet> Clone for Token<S> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<S: TokenSet> Copy for Token<S> {}
impl<S: TokenSet> PartialEq for Token<S> {
    fn eq(&self, other: &Self) -> bool {
        self.idx == other.idx
    }
}
impl<S: TokenSet> Eq for Token<S> {}
impl<S: TokenSet> std::hash::Hash for Token<S> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.idx.hash(state);
    }
}
impl<S: TokenSet> std::fmt::Debug for Token<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Token({})", self.idx.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenAtOffset {
    None,
    Single(TokenIdx),
    Between { left: TokenIdx, right: TokenIdx },
}

/// A file's tokens as two parallel arrays: kinds, and start offsets with one
/// trailing sentinel (the text length). Tokens are contiguous and cover the
/// whole text, so a token's end is the next token's start — gaps and overlaps
/// are unrepresentable, and `text` is recovered by slicing.
///
/// Only [`crate::lexer::lex`] constructs one, in a single step, so there is no
/// half-built state to observe.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Tokens {
    kinds: Box<[TokenKind]>,
    starts: Box<[TextSize]>,
}

impl Tokens {
    pub(crate) fn from_parts(kinds: Vec<TokenKind>, starts: Vec<TextSize>) -> Self {
        debug_assert_eq!(
            starts.len(),
            kinds.len() + 1,
            "one start per token plus the sentinel"
        );
        debug_assert_eq!(
            starts[0],
            TextSize::from(0),
            "the first token starts the text"
        );
        debug_assert!(
            starts.windows(2).all(|w| w[0] < w[1]),
            "token starts must be strictly increasing"
        );
        Self {
            kinds: kinds.into_boxed_slice(),
            starts: starts.into_boxed_slice(),
        }
    }

    pub fn get(&self, idx: TokenIdx) -> Option<TokenKind> {
        self.kinds.get(idx.index()).copied()
    }

    pub fn len(&self) -> usize {
        self.kinds.len()
    }

    pub fn is_empty(&self) -> bool {
        self.kinds.is_empty()
    }

    pub fn heap_bytes(&self) -> usize {
        self.kinds.len() * size_of::<TokenKind>() + self.starts.len() * size_of::<TextSize>()
    }

    pub fn kind(&self, idx: TokenIdx) -> TokenKind {
        self.kinds[idx.index()]
    }

    pub fn range(&self, idx: TokenIdx) -> TextRange {
        TextRange::new(self.starts[idx.index()], self.starts[idx.index() + 1])
    }

    pub fn text_range(&self, span: crate::tree::TokenRange) -> TextRange {
        TextRange::new(
            self.starts[span.start().index()],
            self.starts[span.end().index()],
        )
    }

    pub fn text<'s>(&self, source: &'s str, idx: TokenIdx) -> &'s str {
        &source[self.range(idx)]
    }

    pub fn iter(&self) -> impl Iterator<Item = TokenIdx> + '_ {
        (0..self.kinds.len()).map(|i| {
            TokenIdx(
                u32::try_from(i).unwrap_or_else(|_| unreachable!("a file never has 2^32 tokens")),
            )
        })
    }

    pub fn prev_significant(&self, idx: TokenIdx) -> Option<TokenIdx> {
        (0..idx.0)
            .rev()
            .map(TokenIdx)
            .find(|&i| !self.kind(i).is_trivia())
    }

    pub fn next_significant(&self, idx: TokenIdx) -> Option<TokenIdx> {
        (idx.0 + 1
            ..u32::try_from(self.len())
                .unwrap_or_else(|_| unreachable!("a file never has 2^32 tokens")))
            .map(TokenIdx)
            .find(|&i| !self.kind(i).is_trivia())
    }

    /// The token containing `offset`, or the pair it sits between. The end
    /// of the text belongs to the last token: a cursor there (after the final
    /// identifier of a file with no trailing newline) is on that token.
    pub fn token_at_offset(&self, offset: TextSize) -> TokenAtOffset {
        if self.is_empty() || offset > self.starts[self.len()] {
            return TokenAtOffset::None;
        }
        if offset == self.starts[self.len()] {
            let last = u32::try_from(self.len() - 1)
                .unwrap_or_else(|_| unreachable!("bounded by the token count"));
            return TokenAtOffset::Single(TokenIdx(last));
        }
        let idx = match self.starts[..self.len()].binary_search(&offset) {
            Ok(i) => i,
            Err(i) => i.saturating_sub(1),
        };
        let idx_u32 =
            u32::try_from(idx).unwrap_or_else(|_| unreachable!("bounded by the token count"));
        if self.starts[idx] == offset && idx > 0 {
            return TokenAtOffset::Between {
                left: TokenIdx(idx_u32 - 1),
                right: TokenIdx(idx_u32),
            };
        }
        TokenAtOffset::Single(TokenIdx(idx_u32))
    }
}
