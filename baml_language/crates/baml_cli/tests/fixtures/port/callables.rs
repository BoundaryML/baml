use std::cell::Cell;
use std::sync::Arc;

type Create<T> = Box<dyn Fn() -> T + Send + Sync>;

struct Pool<T> {
    create: Create<T>,
    made: Cell<usize>,
}

impl<T> Pool<T> {
    fn new(create: Create<T>) -> Pool<T> {
        Pool {
            create,
            made: Cell::new(0),
        }
    }

    fn get(&self) -> T {
        self.made.set(self.made.get() + 1);
        (self.create)()
    }
}

fn apply(f: &dyn Fn(usize) -> usize, x: usize) -> usize {
    f(x)
}

fn run(n: usize) -> usize {
    let base = n * 2;
    let pool = Pool::new(Box::new(move || base + 1));
    let triple: Arc<dyn Fn(usize) -> usize> = Arc::new(|x| x * 3);
    let offset = |x| x + n;
    pool.get() + pool.get() + apply(&offset, 10) + triple(4) + pool.made.get()
}

#[test]
fn calls_closures_through_trait_objects() {
    assert_eq!(run(5), 11 + 11 + 15 + 12 + 2);
    assert_eq!(run(0), 1 + 1 + 10 + 12 + 2);
}
