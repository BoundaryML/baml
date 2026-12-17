//! Code whose copies of locals BAML knows more about than Rust does.

#[derive(Debug)] pub enum St { Group { concat: Vec<u32>, n: u32 }, Alt(Alt) }
#[derive(Debug)] pub struct Alt { asts: Vec<u32> }
pub fn pop(stack: &mut Vec<St>, last: u32) -> Result<Vec<u32>, String> {
    let (mut prior, n, alt) = match stack.pop() {
        Some(St::Group { concat, n }) => (concat, n, None),
        Some(St::Alt(alt)) => match stack.pop() {
            Some(St::Group { concat, n }) => (concat, n, Some(alt)),
            None | Some(St::Alt(_)) => return Err("unopened".into()),
        },
        None => return Err("empty".into()),
    };
    match alt { Some(mut alt) => { alt.asts.push(last); prior.extend(alt.asts); } None => prior.push(last) }
    prior.push(n);
    Ok(prior)
}
fn dec(s: &str) -> Result<u32, String> { s.parse::<u32>().map_err(|_| if s.is_empty() { "none".to_string() } else { "bad".to_string() }) }
pub fn counted(a: &str, b: &str, open: bool) -> Result<(u32, u32), String> {
    let start = dec(a);
    let start = match start {
        Ok(n) => n,
        Err(err) if err == "none" => { if open { 0 } else { return Err(err); } }
        err => err?,
    };
    let end = match dec(b) { Ok(n) => n, Err(e) => return Err(e) };
    Ok((start, end))
}
pub enum Kind { Empty, Lit(Vec<u8>), Class(Vec<char>), Rep(Box<Kind>) }
pub fn strip(k: Kind, byte: u8) -> Result<Kind, String> {
    let invalid = || Err("no".to_string());
    Ok(match k {
        Kind::Empty => Kind::Empty,
        Kind::Lit(l) => { if l.iter().any(|&b| b == byte) { return invalid(); } Kind::Lit(l) }
        Kind::Class(mut c) => { if c.is_empty() { return Ok(Kind::Class(c)); } c.retain(|x| *x != byte as char); if c.is_empty() { return invalid(); } Kind::Class(c) }
        Kind::Rep(mut x) => { x = Box::new(strip(*x, byte)?); Kind::Rep(x) }
    })
}

#[test]
fn pops_two_kinds() {
    let group = |concat: &[u32], n| St::Group { concat: concat.to_vec(), n };
    assert_eq!(pop(&mut vec![group(&[1], 2)], 9), Ok(vec![1, 9, 2]));
    let alt = || St::Alt(Alt { asts: vec![5] });
    assert_eq!(pop(&mut vec![group(&[1], 2), alt()], 9), Ok(vec![1, 5, 9, 2]));
    assert_eq!(pop(&mut vec![alt(), alt()], 9), Err("unopened".to_string()));
    assert_eq!(pop(&mut vec![alt()], 9), Err("unopened".to_string()));
    assert_eq!(pop(&mut vec![], 9), Err("empty".to_string()));
}

#[test]
fn passes_an_error_on() {
    assert_eq!(counted("1", "2", false), Ok((1, 2)));
    assert_eq!(counted("", "2", true), Ok((0, 2)));
    assert_eq!(counted("", "2", false), Err("none".to_string()));
    assert_eq!(counted("x", "2", true), Err("bad".to_string()));
    assert_eq!(counted("1", "", true), Err("none".to_string()));
}

#[test]
fn strips_what_it_moves() {
    let text = |k: Result<Kind, String>| match k {
        Ok(Kind::Empty) => "empty".to_string(),
        Ok(Kind::Lit(l)) => format!("lit {}", l.len()),
        Ok(Kind::Class(c)) => format!("class {}", c.len()),
        Ok(Kind::Rep(x)) => format!("rep {}", matches!(*x, Kind::Class(_))),
        Err(e) => e,
    };
    let rep = |k| Kind::Rep(Box::new(k));
    assert_eq!(text(strip(Kind::Empty, b'a')), "empty");
    assert_eq!(text(strip(Kind::Lit(b"xyz".to_vec()), b'a')), "lit 3");
    assert_eq!(text(strip(Kind::Lit(b"xaz".to_vec()), b'a')), "no");
    assert_eq!(text(strip(Kind::Class(vec!['a', 'b']), b'a')), "class 1");
    assert_eq!(text(strip(Kind::Class(vec![]), b'a')), "class 0");
    assert_eq!(text(strip(rep(Kind::Class(vec!['a', 'b'])), b'a')), "rep true");
    assert_eq!(text(strip(rep(Kind::Class(vec!['a'])), b'a')), "no");
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Span { start: usize, end: usize }

impl Span {
    fn len(self) -> usize { self.end - self.start }
}

pub fn first(bytes: &[u8], spans: &[Span]) -> (Vec<u8>, usize) {
    let span = spans[0];
    let Span { start, end } = span;
    let part = &bytes[start..end];
    (part.to_vec(), span.len())
}

#[test]
fn copies_of_copies() {
    assert_eq!(first(b"abcdef", &[Span { start: 1, end: 3 }]), (b"bc".to_vec(), 2));
}
