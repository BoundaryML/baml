//! Locals the source gives the names the compiler gives its own.
struct Counter {
    at: i32,
    seen: Vec<i32>,
}

impl Counter {
    fn next(&mut self) -> i32 {
        self.at += 1;
        self.seen.push(self.at);
        self.at
    }
}

fn parse(text: &str) -> Result<i32, std::num::ParseIntError> {
    let val = text.trim();
    let res = val.parse::<i32>()?;
    let residual = res + 1;
    Ok(residual)
}

/// Each is made before what follows it runs.
fn ordered(counter: &mut Counter) -> Vec<i32> {
    let val = counter.next();
    let res = counter.next();
    let args = counter.next();
    let kind = counter.next();
    let residual = counter.at;
    counter.at = 10;
    let iter = counter.next();
    counter.at = 20;
    vec![iter, residual, kind, args, res, val, counter.at]
}

/// A reference named as a temporary is still to the list it was made of.
fn held(list: &mut Vec<i32>) -> i32 {
    let val = &mut *list;
    val.push(4);
    let res = val.len() as i32;
    list.push(5);
    let args = &list[1..];
    let kind = args.len() as i32;
    res * 10 + kind
}

/// Rebound and changed in a loop.
fn rebound(list: &[i32]) -> i32 {
    let mut iter = list.iter();
    let mut args = 0;
    let kind = iter.next().copied().unwrap_or(7);
    let mut val = kind;
    for x in iter {
        args += x;
        let res = val;
        val = args;
        args += res;
    }
    let left_val = args;
    let right_val = kind;
    assert_eq!(left_val + right_val, args + kind, "sum {}", args);
    let s = format!("{} {}", left_val, right_val);
    left_val * 100 + right_val + val + s.len() as i32
}

struct Cursor {
    items: Vec<i32>,
    at: usize,
}

/// A reference to an item is to the one that was there when it was made.
fn stepped(cursor: &mut Cursor) -> i32 {
    let val = &cursor.items[cursor.at];
    cursor.at += 1;
    let res = &cursor.items[cursor.at];
    cursor.at += 1;
    let kind = &cursor.items[cursor.at..];
    cursor.at = 0;
    *val * 100 + *res * 10 + kind.len() as i32
}

struct Shelf {
    names: Vec<String>,
    at: usize,
}

fn shelved(shelf: &mut Shelf) -> String {
    let val = &shelf.names[shelf.at];
    shelf.at += 1;
    let res = &shelf.names[shelf.at];
    shelf.at += 1;
    let args = &shelf.names[shelf.at..];
    shelf.at = 0;
    format!("{val} {res} {}", args.len())
}

fn pick(o: Option<i32>) -> i32 {
    match o {
        val @ Some(_) => val.unwrap_or(0),
        None => -1,
    }
}

#[test]
fn names() {
    assert_eq!(parse(" 41 "), Ok(42));
    assert!(parse("x").is_err());
    let mut counter = Counter { at: 0, seen: vec![] };
    assert_eq!(ordered(&mut counter), vec![11, 4, 4, 3, 2, 1, 20]);
    assert_eq!(counter.seen, vec![1, 2, 3, 4, 11]);
    let mut list = vec![1, 2, 3];
    assert_eq!(held(&mut list), 44);
    assert_eq!(list, vec![1, 2, 3, 4, 5]);
    assert_eq!(rebound(&[3, 4, 5]), {
        let (mut args, kind) = (0, 3);
        let mut val = kind;
        for x in [4, 5] {
            args += x;
            let res = val;
            val = args;
            args += res;
        }
        args * 100 + kind + val + format!("{} {}", args, kind).len() as i32
    });
    let mut cursor = Cursor { items: vec![7, 8, 9, 6], at: 0 };
    assert_eq!(stepped(&mut cursor), 782);
    let mut shelf = Shelf { names: vec!["a".to_string(), "b".to_string(), "c".to_string()], at: 0 };
    assert_eq!(shelved(&mut shelf), "a b 1");
    assert_eq!(pick(Some(4)), 4);
    assert_eq!(pick(None), -1);
}
