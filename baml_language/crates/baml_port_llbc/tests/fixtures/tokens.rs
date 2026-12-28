use std::ops::{Deref, DerefMut};

#[derive(Clone, Copy, PartialEq)]
enum Token {
    Literal(char),
    Any,
}

struct Tokens(Vec<Token>);

impl Deref for Tokens {
    type Target = Vec<Token>;
    fn deref(&self) -> &Vec<Token> {
        &self.0
    }
}

impl DerefMut for Tokens {
    fn deref_mut(&mut self) -> &mut Vec<Token> {
        &mut self.0
    }
}

fn literal(tokens: &Tokens, start: usize) -> String {
    let mut lit = String::new();
    for t in tokens[start..].iter() {
        match *t {
            Token::Literal(c) => lit.push(c),
            Token::Any => lit.push('?'),
        }
    }
    lit
}

fn shape(n: usize) -> usize {
    let mut tokens = Tokens(vec![]);
    let mut i = 0;
    while i < n {
        tokens.push(Token::Literal('a'));
        i += 1;
    }
    tokens.push(Token::Any);
    let mut literals = 0;
    for t in &*tokens {
        if *t != Token::Any {
            literals += 1;
        }
    }
    let mut last_literal = 0;
    for t in tokens.iter().rev() {
        if *t == Token::Any {
            last_literal += 1;
        } else {
            break;
        }
    }
    let tail = match tokens.last() {
        Some(&Token::Any) => 1,
        _ => 0,
    };
    let empty = tokens[tokens.len()..].is_empty() as usize;
    literals * 1000 + last_literal * 100 + tail * 10 + empty + literal(&tokens, 1).len() * 10000
}

#[test]
fn derefs_through_user_newtypes() {
    assert_eq!(shape(3), 3000 + 100 + 10 + 1 + 30000);
    assert_eq!(shape(1), 1000 + 100 + 10 + 1 + 10000);
}
