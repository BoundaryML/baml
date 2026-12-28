pub enum Token {
    Word(String),
    Number(u32),
    End,
}

fn number(token: &Token) -> Option<u32> {
    let Token::Number(n) = *token else {
        return None;
    };
    Some(n * 2)
}

fn first_word(tokens: &[Token]) -> usize {
    for token in tokens {
        let Token::Word(ref word) = *token else {
            continue;
        };
        return word.len();
    }
    0
}

fn doubled(value: Option<u32>) -> u32 {
    let total = {
        let Some(v) = value else { return 0 };
        let w = v + 1;
        w * 2
    };
    total + 1
}

pub fn score(tokens: &[Token]) -> u32 {
    let mut total = 0;
    for token in tokens {
        total += number(token).unwrap_or(0);
    }
    total + first_word(tokens) as u32 + doubled(Some(4)) + doubled(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scores_tokens() {
        let tokens = vec![
            Token::Number(3),
            Token::End,
            Token::Word("abc".to_string()),
            Token::Number(1),
        ];
        assert_eq!(score(&tokens), 8 + 3 + 11);
    }

    #[test]
    fn scores_nothing() {
        assert_eq!(score(&[]), 11);
    }
}
