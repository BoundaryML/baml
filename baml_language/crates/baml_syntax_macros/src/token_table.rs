//! `#[derive(TokenTable)]` on the token enum.
//!
//! The enum's variants carry Logos's own `#[token("…")]`/`#[regex("…")]`
//! attributes (which `#[derive(Logos)]` consumes) plus our own:
//!
//! - `#[group(trivia | keyword | contextual | punct | literal | invalid)]`,
//!   required — which classification predicate the kind belongs to
//!   (`invalid`: what could not be lexed as intended; exists only to be
//!   reported);
//! - `#[describe = "…"]` — the user-facing description, required for a kind
//!   without a fixed spelling (trivia, literals) and forbidden where there is
//!   one (a keyword, contextual keyword or punctuation variant has exactly one
//!   `#[token("…")]` and is described by it);
//! - `#[spelling = "…"]` — the fixed spelling of a keyword/punctuation kind
//!   that has no Logos pattern because the lexer's driver produces it (`${`
//!   exists only inside template text). Exclusive with `#[token]`/`#[regex]`.
//! - `#[word(baml_words::OWN)]` — a contextual keyword spelled by a constant.
//!   Logos needs a literal, so the kind has no pattern: the lexer's driver
//!   turns a `Word` with that text into it. Code refers to it by kind name,
//!   `Token![Own]`, never by its text. Exclusive with the attributes above
//!   other than `#[group(contextual)]`.
//!
//! From one definition it emits `ALL`, the six `is_*` predicates, `of_word()`,
//! `describe()`, a marker type per kind in `trivia::`/`kw::`/`ctx::`/
//! `punct::`/`lit::`/`invalid::` (for `Token<K>`), and the `Token!`/`TokenKind!` macros
//! that resolve a spelling to its type or kind.

use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::{
    Attribute, Data, DeriveInput, Expr, Fields, Ident, Lit, Meta, Path, Token,
    punctuated::Punctuated, spanned::Spanned as _,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    Trivia,
    /// Comment-shaped tokens that are syntax: `///` doc lines and `//baml:`
    /// directives, which a declaration owns.
    Doc,
    Keyword,
    Contextual,
    Punct,
    Literal,
    Invalid,
}

impl Group {
    fn parse(ident: &Ident) -> syn::Result<Self> {
        Ok(match ident.to_string().as_str() {
            "trivia" => Self::Trivia,
            "doc" => Self::Doc,
            "keyword" => Self::Keyword,
            "contextual" => Self::Contextual,
            "punct" => Self::Punct,
            "literal" => Self::Literal,
            "invalid" => Self::Invalid,
            other => {
                return Err(syn::Error::new(
                    ident.span(),
                    format!(
                        "unknown token group `{other}`; expected trivia, doc, keyword, contextual, punct, literal or invalid"
                    ),
                ));
            }
        })
    }

    fn is_fixed(self) -> bool {
        matches!(self, Self::Keyword | Self::Contextual | Self::Punct)
    }

    fn module(self) -> Ident {
        format_ident!(
            "{}",
            match self {
                Self::Trivia => "trivia",
                Self::Doc => "doc",
                Self::Keyword => "kw",
                Self::Contextual => "ctx",
                Self::Punct => "punct",
                Self::Literal => "lit",
                Self::Invalid => "invalid",
            }
        )
    }
}

struct Variant {
    ident: Ident,
    group: Group,
    /// The value of `describe()`.
    describe: TokenStream,
    spelling: Option<String>,
    /// The constant that spells the kind.
    word: Option<Path>,
}

fn token_spelling(attr: &Attribute) -> syn::Result<String> {
    let Meta::List(list) = &attr.meta else {
        return Err(syn::Error::new(attr.span(), "expected `#[token(\"…\")]`"));
    };
    let args: Punctuated<Expr, Token![,]> = list.parse_args_with(Punctuated::parse_terminated)?;
    match args.first() {
        Some(Expr::Lit(lit)) if matches!(lit.lit, Lit::Str(_)) => {
            let Lit::Str(s) = &lit.lit else {
                unreachable!("matched above")
            };
            Ok(s.value())
        }
        _ => Err(syn::Error::new(
            attr.span(),
            "`#[token(…)]` must start with a string literal",
        )),
    }
}

fn name_value_str(attr: &Attribute) -> syn::Result<String> {
    let Meta::NameValue(nv) = &attr.meta else {
        return Err(syn::Error::new(attr.span(), "expected `#[… = \"…\"]`"));
    };
    let Expr::Lit(lit) = &nv.value else {
        return Err(syn::Error::new(attr.span(), "expected a string literal"));
    };
    let Lit::Str(s) = &lit.lit else {
        return Err(syn::Error::new(attr.span(), "expected a string literal"));
    };
    Ok(s.value())
}

fn parse_variant(variant: &syn::Variant) -> syn::Result<Variant> {
    if !matches!(variant.fields, Fields::Unit) {
        return Err(syn::Error::new(
            variant.span(),
            "token kinds carry no data: the text is in the source",
        ));
    }
    let mut group = None;
    let mut describe = None;
    let mut spelling = None;
    let mut word = None;
    let mut tokens = Vec::new();
    let mut has_regex = false;
    for attr in &variant.attrs {
        if attr.path().is_ident("group") {
            let ident: Ident = attr.parse_args()?;
            group = Some(Group::parse(&ident)?);
        } else if attr.path().is_ident("describe") {
            describe = Some(name_value_str(attr)?);
        } else if attr.path().is_ident("spelling") {
            spelling = Some(name_value_str(attr)?);
        } else if attr.path().is_ident("word") {
            word = Some(attr.parse_args::<Path>()?);
        } else if attr.path().is_ident("token") {
            tokens.push(token_spelling(attr)?);
        } else if attr.path().is_ident("regex") {
            has_regex = true;
        }
    }
    let group = group
        .ok_or_else(|| syn::Error::new(variant.span(), "every token kind needs `#[group(…)]`"))?;
    let (describe, spelling) = if let Some(word) = &word {
        if group != Group::Contextual
            || describe.is_some()
            || spelling.is_some()
            || !tokens.is_empty()
            || has_regex
        {
            return Err(syn::Error::new(
                variant.span(),
                "a `#[word(…)]` is a contextual keyword with no other spelling, pattern or description",
            ));
        }
        (quote! { #word }, None)
    } else if group.is_fixed() {
        if describe.is_some() {
            return Err(syn::Error::new(
                variant.span(),
                "a fixed-spelling kind is described by its spelling; drop `#[describe]`",
            ));
        }
        let spelling = match (spelling, tokens.as_slice(), has_regex) {
            (None, [token], false) => token.clone(),
            (Some(spelling), [], false) => spelling,
            _ => {
                return Err(syn::Error::new(
                    variant.span(),
                    "a keyword, contextual keyword or punctuation kind has exactly one `#[token(\"…\")]`, \
                     or `#[spelling = \"…\"]` if the lexer's driver produces it, and no `#[regex]`",
                ));
            }
        };
        (quote! { #spelling }, Some(spelling))
    } else {
        if spelling.is_some() {
            return Err(syn::Error::new(
                variant.span(),
                "`#[spelling]` is for keyword and punctuation kinds; a trivia, literal or invalid kind has none",
            ));
        }
        let describe = describe.ok_or_else(|| {
            syn::Error::new(
                variant.span(),
                "a trivia, literal or invalid kind needs `#[describe = \"…\"]`",
            )
        })?;
        (quote! { #describe }, None)
    };
    Ok(Variant {
        ident: variant.ident.clone(),
        group,
        describe,
        spelling,
        word,
    })
}

pub(crate) fn token_table(input: &DeriveInput) -> syn::Result<TokenStream> {
    let Data::Enum(data) = &input.data else {
        return Err(syn::Error::new(
            input.span(),
            "`TokenTable` applies to the token kind enum",
        ));
    };
    let name = &input.ident;
    let variants: Vec<Variant> = data
        .variants
        .iter()
        .map(parse_variant)
        .collect::<syn::Result<_>>()?;

    let all = variants.iter().map(|v| &v.ident);
    let predicate = |group: Group, fn_name: &str| {
        let fn_name = format_ident!("{fn_name}");
        let members: Vec<&Ident> = variants
            .iter()
            .filter(|v| v.group == group)
            .map(|v| &v.ident)
            .collect();
        if members.is_empty() {
            quote! { pub const fn #fn_name(self) -> bool { false } }
        } else {
            quote! { pub const fn #fn_name(self) -> bool { matches!(self, #(Self::#members)|*) } }
        }
    };
    let is_trivia = predicate(Group::Trivia, "is_trivia");
    let is_doc = predicate(Group::Doc, "is_doc");
    let is_keyword = predicate(Group::Keyword, "is_keyword");
    let is_contextual = predicate(Group::Contextual, "is_contextual_keyword");
    let is_punct = predicate(Group::Punct, "is_punct");
    let is_literal = predicate(Group::Literal, "is_literal");
    let is_invalid = predicate(Group::Invalid, "is_invalid");
    let describe_arms = variants.iter().map(|v| {
        let ident = &v.ident;
        let text = &v.describe;
        quote! { Self::#ident => #text, }
    });

    let (word_kinds, words): (Vec<&Ident>, Vec<&Path>) = variants
        .iter()
        .filter_map(|v| Some((&v.ident, v.word.as_ref()?)))
        .unzip();
    let contextual = Group::Contextual.module();

    let modules = [
        Group::Trivia,
        Group::Doc,
        Group::Keyword,
        Group::Contextual,
        Group::Punct,
        Group::Literal,
        Group::Invalid,
    ]
    .map(|group| {
        let module = group.module();
        let markers = variants.iter().filter(|v| v.group == group).map(|v| {
            let ident = &v.ident;
            quote! {
                #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
                pub struct #ident;
                impl super::TokenType for #ident {
                    const KIND: super::#name = super::#name::#ident;
                }
            }
        });
        quote! {
            pub mod #module { #(#markers)* }
        }
    });

    let fixed: Vec<&Variant> = variants.iter().filter(|v| v.spelling.is_some()).collect();
    let token_arms = fixed.iter().map(|v| {
        let spelling = v
            .spelling
            .as_deref()
            .unwrap_or_else(|| unreachable!("filtered on `spelling`"));
        let module = v.group.module();
        let ident = &v.ident;
        quote! { (#spelling) => { $crate::token::Token<$crate::token::#module::#ident> }; }
    });
    let kind_arms = fixed.iter().map(|v| {
        let spelling = v
            .spelling
            .as_deref()
            .unwrap_or_else(|| unreachable!("filtered on `spelling`"));
        let ident = &v.ident;
        quote! { (#spelling) => { $crate::token::#name::#ident }; }
    });

    Ok(quote! {
        impl #name {
            pub const ALL: &'static [#name] = &[#(Self::#all,)*];

            #is_trivia
            #is_doc
            #is_keyword
            #is_contextual
            #is_punct
            #is_literal
            #is_invalid

            /// The kinds spelled by a constant (`#[word(…)]`).
            pub const WORDS: &'static [#name] = &[#(Self::#word_kinds,)*];

            /// The kind that a constant spells `text`, if there is one.
            pub(crate) fn of_word(text: &str) -> Option<Self> {
                match text {
                    #(#words => Some(Self::#word_kinds),)*
                    _ => None,
                }
            }

            pub const fn describe(self) -> &'static str {
                match self { #(#describe_arms)* }
            }
        }

        #(#modules)*

        /// The marker types of the kinds spelled by a constant.
        pub mod word {
            pub use super::#contextual::{#(#word_kinds),*};
        }

        /// The type of a token field, by spelling or by name, like `syn::Token!`:
        ///
        /// - `Token!["{"]`, `Token!["function"]`, `Token!["map"]` — a fixed
        ///   token (punctuation, keyword or contextual keyword), by its spelling;
        /// - `Token![Word]`, `Token![TemplateChunk]` — a token whose text varies,
        ///   by kind name;
        /// - `Token![Own]` — a keyword spelled by a constant, by kind name;
        /// - `Token![LetIntroducer]`, `Token![Ident]` — one of a set of kinds.
        #[macro_export]
        macro_rules! Token {
            #(#token_arms)*
            ($name_:ident) => { $crate::token::Token<$crate::token::by_name::$name_> };
        }

        #[macro_export]
        macro_rules! TokenKind {
            #(#kind_arms)*
        }
    })
}
