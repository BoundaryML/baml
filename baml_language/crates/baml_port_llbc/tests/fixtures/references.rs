//! Writes through `&mut` to what BAML holds by value.

fn bump(x: &mut usize) {
    *x += 1;
}

fn bump_twice(x: &mut usize) -> usize {
    let before = *x;
    bump(x);
    bump(&mut *x);
    before
}

fn mark(s: &mut String, count: &mut usize) -> Option<u32> {
    if s.is_empty() {
        return None;
    }
    *count += 1;
    s.push_str("+");
    Some(s.len() as u32)
}

fn checked(x: &mut usize, fail: bool) -> Result<usize, String> {
    *x += 1;
    if fail {
        return Err(String::from("failed"));
    }
    Ok(*x)
}

fn both(x: &mut usize) -> Result<usize, String> {
    let a = checked(x, false)?;
    let b = checked(x, *x > 4)?;
    Ok(a + b)
}

struct Tally {
    hits: usize,
    last: Option<usize>,
    log: Vec<usize>,
    name: String,
}

impl Tally {
    fn hit(&mut self, x: usize) {
        bump(&mut self.hits);
        self.last = Some(x);
        self.log.push(x);
        rename(&mut self.name);
        if let Some(last) = &mut self.last {
            *last += 10;
        }
    }
}

fn rename(s: &mut String) {
    s.push_str("!");
}

fn reset(t: &mut Tally) {
    *t = Tally {
        hits: 100,
        last: None,
        log: vec![],
        name: String::from("new"),
    };
}

fn replace_list(v: &mut Vec<usize>) -> usize {
    let old = std::mem::replace(v, vec![7]);
    v.extend_from_slice(&[8]);
    old.len()
}

#[test]
fn parameters_return_their_new_values() {
    let mut n = 1;
    assert_eq!(bump_twice(&mut n), 1);
    assert_eq!(n, 3);
    let mut s = String::from("12");
    let mut count = 0;
    assert_eq!(mark(&mut s, &mut count), Some(3));
    assert_eq!(mark(&mut s, &mut count), Some(4));
    assert_eq!(mark(&mut String::new(), &mut count), None);
    assert_eq!((s.as_str(), count), ("12++", 2));
}

#[test]
fn an_error_keeps_what_was_written() {
    let mut n = 1;
    assert_eq!(both(&mut n), Ok(5));
    assert_eq!(n, 3);
    assert_eq!(both(&mut n), Ok(9));
    assert_eq!(both(&mut n), Err(String::from("failed")));
    assert_eq!(n, 7);
}

#[test]
fn fields_change_through_references() {
    let mut t = Tally {
        hits: 0,
        last: None,
        log: vec![],
        name: String::from("t"),
    };
    t.hit(1);
    t.hit(2);
    assert_eq!(t.hits, 2);
    assert_eq!(t.last, Some(12));
    assert_eq!(t.name, "t!!");
    reset(&mut t);
    assert_eq!(t.hits, 100);
    assert_eq!(t.log.len(), 0);
    t.hit(3);
    assert_eq!(t.hits, 101);
}

#[test]
fn a_replaced_list_is_the_same_list() {
    let mut v = vec![1, 2, 3];
    assert_eq!(replace_list(&mut v), 3);
    assert_eq!(v, vec![7, 8]);
}

#[test]
fn elements_change_through_references() {
    let mut v = vec![1, 2];
    let x = &mut v[1];
    *x += 5;
    v[0] *= 3;
    bump(&mut v[0]);
    assert_eq!(v, vec![4, 7]);
}

#[test]
fn a_closure_owns_what_it_copied() {
    let mut n = 1;
    let mut next = move || {
        n += 1;
        n
    };
    assert_eq!(next() + next(), 5);
    assert_eq!(n, 1);
    let read = move || n;
    n = 10;
    assert_eq!(read() + n, 11);
    let mut add = |x: usize| n += x;
    add(1);
    add(2);
    assert_eq!(n, 13);
}

/// Counts down the larger one until both are the same.
fn levelled(mut a: u32, mut b: u32) -> (u32, u32, u32) {
    let mut steps = 0;
    loop {
        let (larger, name) = if a > b { (&mut a, 1) } else { (&mut b, 2) };
        if steps == 10 {
            break;
        }
        match larger.checked_sub(name) {
            Some(n) => *larger = n,
            None => break,
        }
        steps += 1;
    }
    (a, b, steps)
}

fn add(to: &mut i64, n: i64) {
    *to += n;
}

#[test]
fn a_chosen_reference_writes_to_its_place() {
    assert_eq!(levelled(9, 4), (1, 0, 10));
    assert_eq!(levelled(1, 5), (1, 1, 2));
    let (mut x, mut y, mut z) = (1, 2, 3);
    for i in 0..4 {
        let first = &mut x;
        let second = &mut y;
        let chosen = if i == 0 {
            first
        } else if i == 1 {
            second
        } else {
            &mut z
        };
        add(chosen, 10);
        *chosen *= 2;
    }
    assert_eq!((x, y, z), (22, 24, 72));
}
