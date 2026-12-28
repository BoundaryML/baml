//! Drop glue: each type's in one function, which a type that holds itself
//! calls again.

use std::cell::RefCell;

struct Noisy<'a> {
    log: &'a RefCell<Vec<&'static str>>,
    name: &'static str,
}

impl Drop for Noisy<'_> {
    fn drop(&mut self) {
        self.log.borrow_mut().push(self.name);
    }
}

enum Chain<'a> {
    End,
    Link(Noisy<'a>, Box<Chain<'a>>),
}

struct Pair<'a> {
    first: Chain<'a>,
    second: Noisy<'a>,
}

fn noisy<'a>(log: &'a RefCell<Vec<&'static str>>, name: &'static str) -> Noisy<'a> {
    Noisy { log, name }
}

#[test]
fn a_chain_drops_each_link_in_order() {
    let log = RefCell::new(vec![]);
    {
        let end = Box::new(Chain::End);
        let chain = Chain::Link(noisy(&log, "a"), Box::new(Chain::Link(noisy(&log, "b"), end)));
        let _pair = Pair { first: chain, second: noisy(&log, "c") };
    }
    assert_eq!(*log.borrow(), ["a", "b", "c"]);
}

#[test]
fn a_pair_moved_out_of_drops_what_is_left() {
    let log = RefCell::new(vec![]);
    let pair = Pair { first: Chain::End, second: noisy(&log, "c") };
    let Pair { first, second } = pair;
    drop(second);
    assert_eq!(*log.borrow(), ["c"]);
    drop(first);
    assert_eq!(*log.borrow(), ["c"]);
}
