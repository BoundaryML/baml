use std::sync::Mutex;

struct Cache {
    hits: usize,
}

struct Pool {
    stack: Mutex<Vec<Box<Cache>>>,
}

impl Pool {
    fn get(&self) -> Box<Cache> {
        let mut stack = self.stack.lock().unwrap();
        match stack.pop() {
            Some(cache) => cache,
            None => Box::new(Cache { hits: 0 }),
        }
    }

    fn put(&self, cache: Box<Cache>) {
        self.stack.lock().unwrap().push(cache);
    }
}

fn reuse(n: usize) -> usize {
    let pool = Pool {
        stack: Mutex::new(vec![]),
    };
    let mut i = 0;
    while i < n {
        let mut cache = pool.get();
        cache.hits += 1;
        pool.put(cache);
        i += 1;
    }
    let mut flags: Vec<Option<usize>> = vec![None];
    let nested = matches!(flags.pop(), Some(None)) as usize;
    let empty = flags.pop().is_none() as usize;
    let mut extra = vec![1, 2];
    extra.clear();
    pool.get().hits * 100 + nested * 10 + empty + extra.len()
}

#[test]
fn reuses_values_through_a_mutex() {
    assert_eq!(reuse(3), 311);
    assert_eq!(reuse(0), 11);
}
