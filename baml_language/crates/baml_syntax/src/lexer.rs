use logos::{Lexer, Logos};
use text_size::TextSize;

use crate::token::{TokenKind, Tokens};

#[cfg(test)]
mod tests;

fn size(pos: usize) -> TextSize {
    TextSize::try_from(pos).unwrap_or_else(|_| unreachable!("a source file is under 4 GiB"))
}

fn char_len(text: &str, at: usize) -> usize {
    text[at..].chars().next().map_or(1, char::len_utf8)
}

fn to_line_end(lex: &mut Lexer<TokenKind>) {
    let rest = lex.remainder();
    let end = rest.find('\n').map_or(rest.len(), |nl| {
        nl - usize::from(rest[..nl].ends_with('\r'))
    });
    lex.bump(end);
}

pub(crate) fn line_comment(lex: &mut Lexer<TokenKind>) -> TokenKind {
    let rest = lex.remainder();
    let kind = if rest.starts_with('/') && !rest.starts_with("//") {
        TokenKind::DocComment
    } else if rest.starts_with('#') {
        TokenKind::HeaderComment
    } else if rest.starts_with("baml:") || rest.starts_with("rust:") {
        TokenKind::DirectiveComment
    } else {
        TokenKind::LineComment
    };
    to_line_end(lex);
    kind
}

pub(crate) fn block_comment(lex: &mut Lexer<TokenKind>) -> Result<(), TokenKind> {
    let rest = lex.remainder();
    match rest.find("*/") {
        Some(close) => {
            lex.bump(close + 2);
            Ok(())
        }
        None => {
            lex.bump(rest.len());
            Err(TokenKind::UnclosedBlockComment)
        }
    }
}

pub(crate) fn quoted_body(lex: &mut Lexer<TokenKind>) -> Result<(), TokenKind> {
    let unclosed = match lex.slice() {
        "\"" => TokenKind::UnclosedString,
        "r\"" => TokenKind::UnclosedRawString,
        "b\"" => TokenKind::UnclosedByteString,
        opener => {
            unreachable!("`quoted_body` is attached to the three quote openers, not {opener:?}")
        }
    };
    let rest = lex.remainder();
    let bytes = rest.as_bytes();
    let mut i = 0;
    let mut content_end = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                lex.bump(i + 1);
                return Ok(());
            }
            b'\\' => {
                i += 1;
                if i < bytes.len() {
                    if bytes[i..].starts_with(b"\r\n") {
                        i += 2;
                    } else if matches!(bytes[i], b' ' | b'\t') {
                        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
                            i += 1;
                        }
                    } else {
                        i += char_len(rest, i);
                    }
                }
                content_end = i;
            }
            b' ' | b'\t' | b'\n' | b'\r' => i += 1,
            _ => {
                i += char_len(rest, i);
                content_end = i;
            }
        }
    }
    lex.bump(content_end);
    Err(unclosed)
}

pub(crate) fn hash(lex: &mut Lexer<TokenKind>) -> TokenKind {
    let rest = lex.remainder();
    if rest.starts_with('!') {
        to_line_end(lex);
        return TokenKind::LineComment;
    }
    let bytes = rest.as_bytes();
    let mut i = 0;
    while bytes
        .get(i)
        .is_some_and(|b| matches!(b, b'#' | b' ' | b'\t' | b'\r' | b'\n'))
    {
        i += 1;
    }
    if bytes.get(i) == Some(&b'"') {
        lex.bump(i + 1);
        return match hash_body(lex) {
            Ok(()) => TokenKind::LegacyHashString,
            Err(unclosed) => unclosed,
        };
    }
    TokenKind::Hash
}

fn hash_body(lex: &mut Lexer<TokenKind>) -> Result<(), TokenKind> {
    let hashes = lex.slice().bytes().filter(|&b| b == b'#').count();
    let rest = lex.remainder();
    let bytes = rest.as_bytes();
    let mut i = 0;
    let mut content_end = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                let mut after = i + 1;
                let mut count = 0;
                let mut last_hash = None;
                while let Some(&b) = bytes.get(after) {
                    match b {
                        b'#' => {
                            count += 1;
                            last_hash = Some(after);
                        }
                        b' ' | b'\t' | b'\n' | b'\r' => {}
                        _ => break,
                    }
                    after += 1;
                }
                if count == hashes
                    && let Some(last) = last_hash
                {
                    lex.bump(last + 1);
                    return Ok(());
                }
                i += 1;
                content_end = i;
            }
            b' ' | b'\t' | b'\n' | b'\r' => i += 1,
            _ => {
                i += char_len(rest, i);
                content_end = i;
            }
        }
    }
    lex.bump(content_end);
    Err(TokenKind::UnclosedHashString)
}

#[derive(Logos, Debug, Clone, Copy, PartialEq, Eq)]
enum Template {
    #[regex("`+")]
    Backticks,
    #[token("${")]
    Interpolation,
    #[regex(r"\\(\r\n|\n|.)")]
    #[token("\\")]
    Escape,
    #[token("$")]
    #[regex(r"[^`$\\]+")]
    Text,
}

#[derive(Debug, Clone, Copy)]
enum Mode {
    Code { depth: u32 },
    Template { ticks: usize },
}

struct Out {
    kinds: Vec<TokenKind>,
    starts: Vec<TextSize>,
}

impl Out {
    fn push(&mut self, kind: TokenKind, start: usize) {
        self.kinds.push(kind);
        self.starts.push(size(start));
    }

    fn finish(mut self, len: usize) -> Tokens {
        self.starts.push(size(len));
        Tokens::from_parts(self.kinds, self.starts)
    }
}

pub fn lex(text: &str) -> Tokens {
    let mut out = Out {
        kinds: Vec::with_capacity(text.len() / 4),
        starts: Vec::with_capacity(text.len() / 4 + 1),
    };
    let mut modes = vec![Mode::Code { depth: 0 }];
    let mut code = TokenKind::lexer(text);
    'code: while let Some(step) = code.next() {
        let start = code.span().start;
        let kind = match step {
            Ok(kind) | Err(kind) => kind,
        };
        match kind {
            TokenKind::BacktickStart => {
                out.push(TokenKind::BacktickStart, start);
                modes.push(Mode::Template {
                    ticks: code.span().len(),
                });
                let mut template: Lexer<Template> = code.morph();
                let resume = run_template(&mut template, &mut modes, &mut out);
                code = template.morph();
                if let Resume::End = resume {
                    break 'code;
                }
            }
            TokenKind::LBrace => {
                out.push(TokenKind::LBrace, start);
                let Some(Mode::Code { depth }) = modes.last_mut() else {
                    unreachable!("code tokens are only lexed in code mode")
                };
                *depth += 1;
            }
            TokenKind::RBrace => {
                out.push(TokenKind::RBrace, start);
                let Some(Mode::Code { depth }) = modes.last_mut() else {
                    unreachable!("code tokens are only lexed in code mode")
                };
                if *depth > 0 {
                    *depth -= 1;
                } else if modes.len() > 1 {
                    modes.pop();
                    let mut template: Lexer<Template> = code.morph();
                    let resume = run_template(&mut template, &mut modes, &mut out);
                    code = template.morph();
                    if let Resume::End = resume {
                        break 'code;
                    }
                }
            }
            kind => out.push(kind, start),
        }
    }
    out.finish(text.len())
}

enum Resume {
    Code,
    End,
}

fn run_template(lexer: &mut Lexer<Template>, modes: &mut Vec<Mode>, out: &mut Out) -> Resume {
    let Some(Mode::Template { ticks }) = modes.last().copied() else {
        unreachable!("run_template is entered in template mode")
    };
    let mut chunk_start: Option<usize> = None;
    loop {
        let Some(step) = lexer.next() else {
            if let Some(start) = chunk_start {
                out.push(TokenKind::TemplateChunk, start);
            }
            return Resume::End;
        };
        let span = lexer.span();
        match step {
            Err(()) | Ok(Template::Text | Template::Escape) => {
                chunk_start.get_or_insert(span.start);
            }
            Ok(Template::Interpolation) => {
                if let Some(start) = chunk_start {
                    out.push(TokenKind::TemplateChunk, start);
                }
                out.push(TokenKind::DollarLBrace, span.start);
                modes.push(Mode::Code { depth: 0 });
                return Resume::Code;
            }
            Ok(Template::Backticks) => {
                if span.len() < ticks {
                    chunk_start.get_or_insert(span.start);
                    continue;
                }
                let close_start = span.end - ticks;
                if close_start > span.start {
                    chunk_start.get_or_insert(span.start);
                }
                if let Some(start) = chunk_start {
                    out.push(TokenKind::TemplateChunk, start);
                }
                out.push(TokenKind::BacktickEnd, close_start);
                modes.pop();
                return Resume::Code;
            }
        }
    }
}

pub fn is_identifier(text: &str) -> bool {
    use crate::token::{Ident, TokenIdx, TokenSet as _};
    let tokens = lex(text);
    tokens.len() == 1 && Ident::KINDS.contains(tokens.kind(TokenIdx(0)))
}
