use std::cell::{Cell, RefCell};
use std::rc::Rc;

struct Counter {
    hits: Rc<RefCell<usize>>,
    seen: Cell<bool>,
}

fn bump(counter: &Counter, by: usize) {
    *counter.hits.borrow_mut() += by;
    counter.seen.set(true);
}

fn tally(n: usize) -> usize {
    let shared = Rc::new(RefCell::new(0));
    let a = Counter {
        hits: Rc::clone(&shared),
        seen: Cell::new(false),
    };
    let b = Counter {
        hits: shared.clone(),
        seen: Cell::new(false),
    };
    bump(&a, n);
    bump(&b, 1);
    {
        let mut guard = shared.borrow_mut();
        *guard = *guard * 2;
    }
    let items = RefCell::new(vec![1, 2]);
    items.borrow_mut().push(n);
    let old = a.seen.replace(false);
    let base: usize = Default::default();
    let copy = [3, 4].to_vec();
    let flags = if old && b.seen.get() && !a.seen.get() {
        100
    } else {
        0
    };
    let total = base + *shared.borrow() + items.borrow().len() + copy.len() + flags;
    total
}

#[test]
fn shares_cells_between_holders() {
    assert_eq!(tally(4), 10 + 3 + 2 + 100);
    assert_eq!(tally(0), 2 + 3 + 2 + 100);
}
