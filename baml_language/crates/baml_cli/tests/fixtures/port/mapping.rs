#[derive(Debug, PartialEq)]
struct Error {
    glob: Option<String>,
    kind: String,
}

fn is_sep(c: char) -> bool {
    c == '/'
}

fn first_char(text: &str) -> Option<char> {
    for c in text.chars() {
        return Some(c);
    }
    None
}

fn parse(text: &str) -> Result<usize, String> {
    if text.is_empty() {
        Err("empty".to_string())
    } else {
        Ok(text.len())
    }
}

fn checked(text: &str) -> Result<usize, Error> {
    parse(text).map_err(|err| Error {
        glob: Some(text.to_string()),
        kind: err,
    })
}

pub fn summary(text: &str) -> String {
    let doubled = parse(text).map(|n| n * 2);
    let first = first_char(text);
    let starts = first.map_or(true, std::path::is_separator);
    let local = first.map_or(false, is_sep);
    let upper = first.map_or(false, |c| c.is_ascii_uppercase());
    let err = match checked(text) {
        Ok(n) => format!("ok {}", n),
        Err(e) => format!("{} for {}", e.kind, e.glob.unwrap_or_default()),
    };
    format!(
        "{}/{}/{}/{}/{}",
        doubled.unwrap_or(0),
        starts,
        local,
        upper,
        err
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summarizes() {
        assert_eq!(summary("/ab"), "6/true/true/false/ok 3");
        assert_eq!(summary("Ab"), "4/false/false/true/ok 2");
        assert_eq!(summary(""), "0/true/false/false/empty for ");
    }
}
