fn flip(chars: &mut Vec<char>) {
    chars.reverse();
}

fn has_slash(ranges: &[(char, char)]) -> bool {
    ranges.iter().any(|&(start, end)| start <= '/' && '/' <= end)
}

fn all_short(words: &[String]) -> bool {
    words.iter().all(|w| w.len() < 4)
}

fn total(xs: &[usize]) -> usize {
    let mut sum = 0;
    for x in xs {
        sum += *x;
    }
    sum
}

pub fn summary(text: &str) -> String {
    let mut chars: Vec<char> = Vec::with_capacity(text.len());
    for c in text.chars() {
        chars.push(c);
    }
    flip(&mut chars);
    let mut out = String::with_capacity(chars.len());
    for c in chars {
        out.push(c);
    }
    let counts = vec![2usize; 3];
    let bytes = out.clone().into_bytes();
    out.push_str(&total(&counts).to_string());
    out.push_str(&bytes.len().to_string());
    if has_slash(&[('a', 'z'), ('.', '0')]) {
        out.push('S');
    }
    if !has_slash(&*vec![('a', 'b')]) {
        out.push('N');
    }
    if all_short(&["ab".to_string(), "abc".to_string()]) {
        out.push('A');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summarizes() {
        assert_eq!(summary("abc"), "cba63SNA");
    }
}
