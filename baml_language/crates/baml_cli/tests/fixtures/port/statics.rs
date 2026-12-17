use std::cell::OnceCell;
use std::sync::{LazyLock, OnceLock};

static NAMES: &[&str] = &["alpha", "beta", "gamma"];
static GREETING: LazyLock<String> = LazyLock::new(|| format!("hello {}", NAMES[0]));

struct Index {
    names: Vec<String>,
}

fn index() -> &'static Index {
    static INDEX: OnceLock<Index> = OnceLock::new();
    INDEX.get_or_init(|| {
        let mut names = vec![];
        for name in NAMES.iter() {
            names.push(name.to_uppercase());
        }
        Index { names: names }
    })
}

struct Doc {
    text: String,
    words: OnceCell<usize>,
}

impl Doc {
    fn word_count(&self) -> usize {
        *self.words.get_or_init(|| {
            let mut count = 0;
            for line in self.text.lines() {
                if !line.trim().is_empty() {
                    count += 1;
                }
            }
            count
        })
    }
}

pub fn describe(n: usize) -> String {
    let doc = Doc {
        text: "one\n\n two \nthree\n".to_string(),
        words: OnceCell::new(),
    };
    format!(
        "{}|{}|{}|{}",
        *GREETING,
        index().names[n],
        doc.word_count(),
        GREETING.len()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describes() {
        assert_eq!(describe(1), "hello alpha|BETA|3|11");
    }
}
