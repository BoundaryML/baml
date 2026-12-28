//! `async` functions and blocks, and futures written or polled by hand.

use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

pub struct Countdown(pub u32);
impl Future for Countdown {
    type Output = &'static str;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        if self.0 == 0 {
            return Poll::Ready("done");
        }
        self.0 -= 1;
        cx.waker().wake_by_ref();
        Poll::Pending
    }
}

pub async fn add(a: u32, b: u32) -> u32 {
    a + b
}

pub async fn run(names: Vec<String>) -> Result<String, String> {
    let mut out = String::new();
    for name in &names {
        let n = add(name.len() as u32, 1).await;
        if n > 5 {
            return Err(name.clone());
        }
        out.push_str(Countdown(n).await);
    }
    let tail = async { names.len() }.await;
    Ok(format!("{out}{tail}"))
}

/// Runs futures without a runtime.
pub fn block_on<F: Future>(future: F) -> F::Output {
    let mut future = Box::pin(future);
    let mut cx = Context::from_waker(std::task::Waker::noop());
    loop {
        if let Poll::Ready(value) = future.as_mut().poll(&mut cx) {
            return value;
        }
        std::thread::yield_now();
    }
}

#[test]
fn awaits() {
    let names = vec!["ab".to_string(), "c".to_string()];
    assert_eq!(block_on(run(names)), Ok("donedone2".to_string()));
    let long = vec!["abcdefgh".to_string()];
    assert_eq!(block_on(run(long)), Err("abcdefgh".to_string()));
}

async fn boxed(n: u32) -> u32 {
    let later: Pin<Box<dyn Future<Output = u32>>> = Box::pin(add(n, 10));
    let sum: u32 = later.await + apply(async move { n * 2 }).await;
    apply(Countdown(1)).await;
    sum
}

async fn apply<F: Future>(f: F) -> F::Output {
    f.await
}

async fn typed<F>(f: F) -> u32
where
    F: Future<Output = u32>,
{
    f.await + 1
}

fn make(flag: bool) -> impl Future<Output = u32> {
    async move { if flag { 1 } else { 2 } }
}

#[test]
fn held() {
    assert_eq!(block_on(boxed(5)), 25);
    assert_eq!(block_on(typed(make(true))), 2);
    assert_eq!(block_on(apply(Countdown(2))), "done");
    block_on(async { apply(async {}).await });
}

#[test]
fn polls_by_hand() {
    let mut turns = 0;
    let third = std::future::poll_fn(|cx| {
        turns += 1;
        if turns < 3 {
            cx.waker().wake_by_ref();
            return Poll::Pending;
        }
        Poll::Ready(turns)
    });
    assert_eq!(block_on(third), 3);
    assert!(block_on(std::future::ready(true)));
}

/// Polls both until both are done, as `join!` does.
async fn both<A: Future, B: Future>(a: A, b: B) -> (A::Output, B::Output) {
    let (mut a, mut b) = (Box::pin(a), Box::pin(b));
    let (mut first, mut second) = (None, None);
    std::future::poll_fn(move |cx| {
        if first.is_none() {
            if let Poll::Ready(value) = a.as_mut().poll(cx) {
                first = Some(value);
            }
        }
        if second.is_none() {
            if let Poll::Ready(value) = b.as_mut().poll(cx) {
                second = Some(value);
            }
        }
        if first.is_some() && second.is_some() {
            return Poll::Ready((first.take().unwrap(), second.take().unwrap()));
        }
        Poll::Pending
    })
    .await
}

#[test]
fn concurrently() {
    assert_eq!(block_on(both(add(1, 2), Countdown(3))), (3, "done"));
    assert_eq!(block_on(both(boxed(1), both(add(1, 1), add(2, 2)))), (13, (2, 4)));
}

type Log = std::rc::Rc<std::cell::RefCell<Vec<&'static str>>>;

struct Noted(Log, &'static str);

impl Drop for Noted {
    fn drop(&mut self) {
        self.0.borrow_mut().push(self.1);
    }
}

async fn noted(log: Log) {
    let _outer = Noted(log.clone(), "outer");
    log.borrow_mut().push("starts");
    add(1, 2).await;
    {
        let _inner = Noted(log.clone(), "inner");
        add(3, 4).await;
    }
    log.borrow_mut().push("ends");
}

#[test]
fn runs_when_awaited() {
    let log = Log::default();
    let later = noted(log.clone());
    log.borrow_mut().push("made");
    block_on(later);
    let expected = ["made", "starts", "inner", "ends", "outer"];
    assert_eq!(*log.borrow(), expected);
}

async fn first_even(numbers: &[u32]) -> Option<u32> {
    for n in numbers {
        if half(*n).await.is_ok() {
            return Some(*n);
        }
    }
    None
}

async fn half(n: u32) -> Result<u32, String> {
    if n % 2 == 1 {
        return Err(format!("{n} is odd"));
    }
    Ok(n / 2)
}

async fn quarter(n: u32) -> Result<u32, String> {
    let twice = half(n).await?;
    half(twice).await
}

#[test]
fn control_flow() {
    assert_eq!(block_on(first_even(&[3, 5, 6])), Some(6));
    assert_eq!(block_on(first_even(&[])), None);
    assert_eq!(block_on(quarter(12)), Ok(3));
    assert_eq!(block_on(quarter(6)), Err("3 is odd".to_string()));
}

trait Store {
    fn load(&self, key: &str) -> Pin<Box<dyn Future<Output = Option<u32>> + '_>>;
}

struct One(u32);

impl Store for One {
    fn load(&self, key: &str) -> Pin<Box<dyn Future<Output = Option<u32>> + '_>> {
        let found = key == "one";
        Box::pin(async move { found.then_some(self.0) })
    }
}

trait Sized2 {
    async fn size(&self, by: u32) -> u32;
}

impl Sized2 for One {
    async fn size(&self, by: u32) -> u32 {
        add(self.0, by).await
    }
}

async fn sized<S: Sized2>(s: S) -> u32 {
    s.size(1).await + s.size(2).await
}

#[test]
fn in_traits() {
    let store: Box<dyn Store> = Box::new(One(7));
    assert_eq!(block_on(store.load("one")), Some(7));
    assert_eq!(block_on(store.load("two")), None);
    assert_eq!(block_on(sized(One(10))), 23);
}

/// Its output is in terms of the bounds of its impl.
struct Then<F, G> {
    first: F,
    then: G,
}

impl<T, G: Fn(F::Output) -> T, F: Future + Unpin> Future for Then<F, G>
where
    G: Unpin,
{
    type Output = Option<T>;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        match Pin::new(&mut this.first).poll(cx) {
            Poll::Ready(value) => Poll::Ready(Some((this.then)(value))),
            Poll::Pending => Poll::Pending,
        }
    }
}

struct Same<F>(F);

impl<F: Future + Unpin> Future for Same<F> {
    type Output = F::Output;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
        Pin::new(&mut self.0).poll(cx)
    }
}

async fn combined() -> Option<usize> {
    let text = Same(Countdown(2)).await;
    let then = Then {
        first: Same(Countdown(1)),
        then: |s: &'static str| s.len(),
    };
    then.await.map(|n| n + text.len())
}

#[test]
fn in_generic_types() {
    assert_eq!(block_on(Same(Box::pin(add(1, 2)))), 3);
    assert_eq!(block_on(combined()), Some(8));
}

trait Source {
    type Item;
    fn first(&self) -> Self::Item;
    /// What it gives is in terms of the trait's own types.
    async fn twice(&self) -> (Self::Item, Self::Item) {
        (self.first(), self.first())
    }
}

impl Source for One {
    type Item = u32;
    fn first(&self) -> u32 {
        self.0
    }
}

async fn pair<S: Source>(s: &S) -> (S::Item, S::Item) {
    let both = s.twice();
    both.await
}

#[test]
fn of_trait_types() {
    assert_eq!(block_on(pair(&One(4))), (4, 4));
    assert_eq!(block_on(One(5).twice()), (5, 5));
}
