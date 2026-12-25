enum Event {
    Stop,
    Count(usize),
    Point { x: usize, y: usize },
    Pair(usize, usize),
}

fn classify(event: Event) -> usize {
    match event {
        Event::Stop => 0,
        Event::Count(n) | Event::Pair(n, _) if n > 4 => n,
        Event::Count(1..=3) => 1,
        Event::Point { x, y } => x + y,
        Event::Pair(_, y) => y,
        _ => 2,
    }
}

fn tuple(pair: (usize, bool)) -> usize {
    match pair {
        (0 | 1, true) => 7,
        (n, _) => n,
    }
}

fn bytes(input: &[u8]) -> usize {
    match input {
        [0, rest @ .., 1] => rest.len(),
        _ => 0,
    }
}

fn result(input: Result<usize, usize>) -> usize {
    match input {
        Ok(n) => n,
        Err(e) => e + 2,
    }
}

fn maybe(input: Option<usize>) -> usize {
    match input {
        Some(n) if n > 1 => n,
        Some(_) => 0,
        None => 1,
    }
}

enum Token<'a> {
    Text(&'a str),
    End,
}

fn token(text: &str) -> Token<'_> {
    if text.is_empty() {
        Token::End
    } else {
        Token::Text(text)
    }
}

fn read(input: Result<&str, &str>) -> usize {
    match input {
        Ok(text) => match token(text) {
            Token::Text(s) => s.len(),
            Token::End => 0,
        },
        Err(_) => return 99,
    }
}

#[test]
fn guarded_alternatives() {
    assert_eq!(classify(Event::Stop), 0);
    assert_eq!(classify(Event::Count(2)), 1);
    assert_eq!(classify(Event::Count(4)), 2);
    assert_eq!(classify(Event::Pair(5, 1)), 5);
    assert_eq!(classify(Event::Pair(3, 1)), 1);
    assert_eq!(classify(Event::Point { x: 3, y: 4 }), 7);
}

#[test]
fn destructure() {
    assert_eq!(tuple((1, true)), 7);
    assert_eq!(tuple((1, false)), 1);
    assert_eq!(bytes(&[0, 4, 5, 1]), 2);
    assert_eq!(bytes(&[0, 4, 5, 2]), 0);
}

#[test]
fn distinct_tags() {
    assert_eq!(result(Err(7)), 9);
    assert_eq!(result(Ok(7)), 7);
    assert_eq!(maybe(Some(9)), 9);
    assert_eq!(maybe(Some(1)), 0);
    assert_eq!(maybe(None), 1);
    assert_eq!(read(Ok("abc")), 3);
    assert_eq!(read(Ok("")), 0);
    assert_eq!(read(Err("abc")), 99);
}

/// Arms that give tuples of different types, and one that leaves.
fn joined(xs: &[u32]) -> Option<(u32, Option<String>)> {
    let mut last = (0, None);
    for &x in xs {
        let (n, name) = if x == 0 {
            (x, None)
        } else {
            let name = match maybe(Some(x as usize)) {
                9 => Some(format!("nine {x}")),
                1 => return None,
                _ => continue,
            };
            (x * 2, name)
        };
        last = (last.0 + n, name.or(last.1));
    }
    Some(last)
}

#[test]
fn joined_tuples() {
    assert_eq!(joined(&[0, 0]), Some((0, None)));
    println!("{:?} {:?} {:?}", joined(&[9, 0]), joined(&[3, 9]), joined(&[5]));
}

/// A byte string in a pattern compares bytes through raw pointers.
pub fn unit(name: &[u8]) -> Option<u32> {
    match name {
        b"secs" => Some(1),
        b"nanos" | b"ns" => Some(1_000_000_000),
        [b'x', rest @ ..] => Some(rest.len() as u32),
        _ => None,
    }
}

#[test]
fn byte_strings() {
    assert_eq!(unit(b"secs"), Some(1));
    assert_eq!(unit(b"nanos"), Some(1_000_000_000));
    assert_eq!(unit(b"ns"), Some(1_000_000_000));
    assert_eq!(unit(b"nano"), None);
    assert_eq!(unit(b"xyz"), Some(2));
    assert_eq!(unit(b""), None);
}
