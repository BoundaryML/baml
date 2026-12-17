struct Parser<'a> {
    chars: std::iter::Peekable<std::str::Chars<'a>>,
    cur: Option<char>,
}

impl<'a> Parser<'a> {
    fn bump(&mut self) -> Option<char> {
        self.cur = self.chars.next();
        self.cur
    }

    fn peek(&mut self) -> Option<char> {
        self.chars.peek().copied()
    }

    // Counts `**` runs, restoring the position after a lone `*`.
    fn stars(&mut self) -> usize {
        let mut runs = 0;
        while let Some(c) = self.bump() {
            if c != '*' {
                continue;
            }
            let saved = self.chars.clone();
            if self.peek() == Some('*') {
                self.bump();
                runs += 1;
            } else {
                self.chars = saved;
            }
        }
        runs
    }
}

fn count(pattern: &str) -> usize {
    let mut parser = Parser {
        chars: pattern.chars().peekable(),
        cur: None,
    };
    let runs = parser.stars();
    let done = if parser.peek().is_none() && parser.cur.is_none() {
        100
    } else {
        0
    };
    runs + done
}

#[test]
fn tokenizes_with_peekable_chars() {
    assert_eq!(count("a/**/b/*"), 101);
    assert_eq!(count("****x*"), 102);
}

fn separators(path: &str) -> usize {
    let mut n = 0;
    for c in path.chars() {
        if std::path::is_separator(c) {
            n += 1;
        }
    }
    n
}

#[test]
fn counts_unix_separators() {
    assert_eq!(separators("a/b/c"), 2);
}
