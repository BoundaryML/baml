#[derive(Clone, Debug, PartialEq)]
struct Tokens(Vec<Token>);

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Literal(char),
    Any,
    Class { negated: bool, ranges: Vec<(char, char)> },
    Alternates(Vec<Tokens>),
}

fn class(negated: bool, ranges: &[(char, char)]) -> Token {
    Token::Class {
        negated: negated,
        ranges: ranges.to_vec(),
    }
}

fn alternates(words: &[&str]) -> Token {
    let mut alts = Vec::new();
    for word in words {
        let mut tokens = Vec::new();
        for c in word.chars() {
            tokens.push(Token::Literal(c));
        }
        alts.push(Tokens(tokens));
    }
    Token::Alternates(alts)
}

pub fn same(kind: u32) -> bool {
    let name = "ab".to_string();
    let named = name == "ab" && "ab" == name.as_str();
    let token = match kind {
        0 => Token::Any,
        1 => class(false, &[('a', 'z')]),
        _ => alternates(&["ab", "c"]),
    };
    let expected = match kind {
        0 => Token::Any,
        1 => class(false, &[('a', 'z')]),
        _ => alternates(&["ab", "c"]),
    };
    named && token == expected && token != Token::Literal('x') && token != alternates(&["ab", "d"])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_tokens() {
        assert!(same(0));
        assert!(same(1));
        assert!(same(2));
    }
}
