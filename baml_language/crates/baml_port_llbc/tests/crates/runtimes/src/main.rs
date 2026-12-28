//! A crate on tokio: its runtime, tasks and timers are BAML's own, and a
//! future of a crate that stays in Rust runs on a runtime of the shim.

use std::time::Duration;
use tokio::runtime::{Builder, Runtime};
use tokio::time::{sleep, timeout};

async fn add(a: u32, b: u32) -> u32 {
    a + b
}

async fn slow(n: u32, millis: u64) -> u32 {
    sleep(Duration::from_millis(millis)).await;
    n
}

fn blocks() -> (u32, u32, u32) {
    let made = Runtime::new().unwrap();
    let built = Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let current = Builder::new_current_thread().enable_time().build().unwrap();
    let handle = built.handle().clone();
    (
        made.block_on(add(1, 2)),
        handle.block_on(async { add(3, 4).await + 1 }),
        current.block_on(slow(9, 1)),
    )
}

async fn joined() -> Vec<u32> {
    let tasks: Vec<_> = (1..=3).map(|n| tokio::spawn(slow(n, 4 - n as u64))).collect();
    let mut out = vec![];
    for task in tasks {
        out.push(task.await.unwrap());
    }
    let blocking = tokio::task::spawn_blocking(|| 10);
    out.push(blocking.await.unwrap());
    tokio::task::yield_now().await;
    out
}

async fn failing(fail: bool) -> Result<u32, String> {
    let task = tokio::spawn(async move {
        if fail {
            panic!("the task failed");
        }
        5
    });
    match task.await {
        Ok(n) => Ok(n),
        Err(e) => Err(format!("panicked: {}", e.is_panic())),
    }
}

async fn timed(millis: u64) -> Option<u32> {
    timeout(Duration::from_millis(20), slow(7, millis)).await.ok()
}

async fn aborted() -> bool {
    let task = tokio::spawn(slow(1, 10_000));
    task.abort();
    let done = task.await;
    done.is_err_and(|e| e.is_cancelled())
}

async fn fetched(keys: &[&str]) -> Vec<Result<usize, String>> {
    let client = remote::Client::new(1);
    let mut out = vec![];
    for key in keys {
        out.push(client.fetch(key).await);
    }
    out.push(Ok(remote::double(21).await as usize));
    out
}

/// Each way an error that Rust holds comes from a future that Rust holds.
async fn found(keys: &[&str]) -> Vec<String> {
    let client = remote::Client::new(1);
    let mut out = vec![];
    for key in keys {
        let code = |e: remote::Failure| e.code();
        let measured = client.measure(key).await.map_err(code);
        let checked = client.check(key).await.map_err(code);
        let found = client.find(key).await.map_err(code);
        let next = client.next(key).await.map(|r| r.map_err(code));
        out.push(format!("{measured:?} {checked:?} {found:?} {next:?}"));
    }
    out
}

#[tokio::main]
async fn main() {
    println!("{:?}", tokio::task::spawn_blocking(blocks).await.unwrap());
    println!("{:?}", joined().await);
    println!("{:?} {:?}", failing(false).await, failing(true).await);
    println!("{:?} {:?}", timed(1).await, timed(10_000).await);
    println!("{}", aborted().await);
    println!("{:?}", fetched(&["one", "", "three"]).await);
    println!("{:?}", found(&["one", "", "none"]).await);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn adds() {
        assert_eq!(add(1, 2).await, 3);
    }

    #[test]
    fn blocks_on() {
        assert_eq!(blocks(), (3, 8, 9));
    }

    #[tokio::test]
    async fn joins() {
        assert_eq!(joined().await, [1, 2, 3, 10]);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_panic_is_an_error() {
        assert_eq!(failing(false).await, Ok(5));
        assert_eq!(failing(true).await, Err("panicked: true".to_string()));
    }

    #[tokio::test]
    async fn times_out() {
        assert_eq!(timed(1).await, Some(7));
        assert_eq!(timed(10_000).await, None);
        assert!(aborted().await);
    }

    #[tokio::test]
    async fn awaits_what_rust_holds() {
        let expected = [Ok(1), Err("no key".to_string()), Ok(42)];
        assert_eq!(fetched(&["a", ""]).await, expected);
    }

    #[tokio::test]
    async fn an_error_rust_holds_is_returned() {
        let expected = [
            "Ok(2) Ok(()) Ok(Some(2)) Some(Ok(2))",
            "Err(8) Err(8) Err(8) Some(Err(8))",
            "Ok(4) Ok(()) Ok(None) None",
        ];
        assert_eq!(found(&["ab", "", "none"]).await, expected);
    }
}
