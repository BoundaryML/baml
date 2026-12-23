use std::sync::{
    Arc,
    atomic::{AtomicI64, Ordering::Relaxed},
};

use baml_library::{
    Array, AsyncBaml, Baml, Handle, Ref, RustObject, Throws, impls,
    root::classes::{Full, Holder},
};

use crate::Package;

static LIVE: AtomicI64 = AtomicI64::new(0);

pub struct Counter {
    next: AtomicI64,
}

impl Counter {
    fn at(at: i64) -> Arc<Self> {
        LIVE.fetch_add(1, Relaxed);
        Arc::new(Self {
            next: AtomicI64::new(at),
        })
    }

    fn current(&self) -> i64 {
        self.next.load(Relaxed)
    }
}

impl Drop for Counter {
    fn drop(&mut self) {
        LIVE.fetch_sub(1, Relaxed);
    }
}

impl impls::root::classes::Counter for Counter {
    fn start(at: i64) -> Arc<Self> {
        Self::at(at)
    }

    fn next(self: Arc<Self>) -> i64 {
        self.next.fetch_add(1, Relaxed)
    }

    fn plus(self: Arc<Self>, other: Arc<Self>) -> Arc<Self> {
        Self::at(self.current() + other.current())
    }

    fn same(self: Arc<Self>) -> Arc<Self> {
        self
    }

    fn write<'s>(self: Arc<Self>, baml: &mut Baml<'s>, into: Handle<'s, Array<i64>>) {
        baml.get_mut(&into).push(self.next());
    }

    async fn next_later(
        self: Arc<Self>,
        baml: &mut AsyncBaml<'_>,
        limit: i64,
    ) -> Result<i64, Throws<Full>> {
        let next = baml.spawn_blocking(move || self.next()).await;
        if next > limit {
            return Err(Full::new(format!("{next} is over {limit}")).into());
        }
        Ok(next)
    }
}

impl impls::root::classes::Namespace for Package {
    type Counter = Counter;

    fn sum(counters: Ref<'_, Array<RustObject>>) -> i64 {
        let counters = counters.iter().map(|counter| counter.get::<Counter>());
        counters
            .map(|counter| counter.expect("a counter").current())
            .sum()
    }

    fn pick(_a: Arc<Counter>, b: Option<Arc<Counter>>) -> Option<Arc<Counter>> {
        b
    }

    fn hold(counter: Arc<Counter>) -> Holder {
        let object = || baml_library::rust_object(counter.clone());
        Holder {
            others: vec![object(), object()],
            counter: object(),
        }
    }

    fn live_counters() -> i64 {
        LIVE.load(Relaxed)
    }
}
