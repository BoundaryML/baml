#[derive(Debug, PartialEq)]
enum Failure { Bad(u32), Worse }

struct Set { items: Vec<u32> }

impl Set {
    fn add(&mut self, n: u32) -> Result<&mut Set, Failure> {
        if n == 13 { return Err(Failure::Bad(n)); }
        self.items.push(n);
        Ok(self)
    }
    fn defaults(&mut self, last: u32) -> &mut Set {
        for n in [1, 2] {
            self.add(n).expect("never fails");
        }
        self.add(last).expect("never fails");
        self
    }
}

fn check(n: u32) -> Result<u32, Failure> {
    if n == 13 { Err(Failure::Worse) } else { Ok(n) }
}

fn unused(n: u32) { check(n).unwrap(); }
fn used(n: u32) -> u32 { check(n).unwrap() + 1 }
fn bound(n: u32) -> u32 { let v = check(n).expect("ok"); v * 2 }
fn ignored(n: u32) { let _ = check(n); }

fn outer(n: u32) -> Result<u32, Failure> {
    let mut s = Set { items: vec![] };
    s.defaults(n);
    Ok(s.items.len() as u32)
}

#[test]
fn fine() {
    assert_eq!(outer(5), Ok(3));
    unused(1);
    assert_eq!(used(1), 2);
    assert_eq!(bound(2), 4);
    ignored(13);
}
#[test]
#[should_panic]
fn unused_panics() { unused(13); }
#[test]
#[should_panic]
fn used_panics() { used(13); }
#[test]
#[should_panic]
fn bound_panics() { bound(13); }
#[test]
#[should_panic]
fn outer_panics() { let _ = outer(13); }
