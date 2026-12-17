fn escape(c: char, out: &mut String) {
    if c == '*' {
        out.push_str("\\\\*");
    } else {
        out.push(c);
    }
}

fn render(pattern: &str, out: &mut String) {
    out.push('^');
    for c in pattern.chars() {
        escape(c, &mut *out);
        escape(c, out);
    }
    out.push('$');
}

fn bump(count: &mut usize, by: usize) -> usize {
    *count += by;
    *count
}

struct Counter {
    hits: usize,
    label: String,
}

pub fn regex(pattern: &str) -> String {
    let mut re = String::new();
    re.push_str("(?-u)");
    render(pattern, &mut re);
    let mut counter = Counter {
        hits: 0,
        label: String::new(),
    };
    let after = bump(&mut counter.hits, 2);
    bump(&mut counter.hits, after);
    render("x", &mut counter.label);
    let mut n = 1;
    if bump(&mut n, 1) == 2 {
        re.push_str(&counter.label);
    }
    re.push_str(&counter.hits.to_string());
    re
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders() {
        assert_eq!(regex("a*"), "(?-u)^aa\\\\*\\\\*$^xx$4");
    }
}
