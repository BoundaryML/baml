use std::time::{Duration, Instant};

use baml_sdk::baml::spawn::CancelToken;
use baml_sdk::throws_test;

const _MAX_CANCELLATION_SECONDS: f64 = 5.0;

fn _assert_cancelled_panic<E: std::fmt::Debug>(exc: baml_sdk::baml_bridge::Error<E>) {
    match exc {
        baml_sdk::baml_bridge::Error::Panic { message, .. } => {
            assert!(message.to_lowercase().contains("cancel"), "{message}");
        }
        other => panic!("expected Error::Panic, got {other:?}"),
    }
}

fn _assert_cancelled_reason<E: std::fmt::Debug>(exc: baml_sdk::baml_bridge::Error<E>) {
    _assert_cancelled_panic(exc);
}

fn _assert_fast_cancellation(start: Instant) {
    let elapsed = start.elapsed().as_secs_f64();
    assert!(
        elapsed < _MAX_CANCELLATION_SECONDS,
        "cancellation took {elapsed:.3}s"
    );
}

#[test]
fn test_cancellation_sync_call_returns_none() {
    throws_test::SleepMs_sync(1).unwrap();
}

#[tokio::test]
async fn test_cancellation_async_call_returns_none() {
    throws_test::SleepMs(1).await.unwrap();
}

#[test]
fn test_cancellation_sync_cancel_via_call_context() {
    let start = Instant::now();
    let ctx = CancelToken::new_sync().unwrap();

    std::thread::scope(|scope| {
        let timer = scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(50));
            ctx.cancel_sync().unwrap();
        });

        let result = throws_test::SleepMs_sync_with_options(60000, &ctx);
        _assert_cancelled_panic(result.unwrap_err());
        timer.join().unwrap();
    });

    _assert_fast_cancellation(start);
}

#[tokio::test]
async fn test_cancellation_async_cancel_via_call_context() {
    let start = Instant::now();
    let ctx = CancelToken::new().await.unwrap();

    let (result, ()) = tokio::join!(throws_test::SleepMs_with_options(60000, &ctx), async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        ctx.cancel().await.unwrap();
    });

    _assert_cancelled_reason(result.unwrap_err());
    _assert_fast_cancellation(start);
}

#[tokio::test]
async fn test_cancellation_async_cancel_via_task_cancel() {
    let start = Instant::now();
    let task = tokio::spawn(throws_test::SleepMs(60000));

    tokio::time::sleep(Duration::from_millis(50)).await;
    task.abort();

    let join_err = task.await.unwrap_err();
    assert!(join_err.is_cancelled());

    _assert_fast_cancellation(start);
}

#[tokio::test]
async fn test_cancellation_async_cancel_via_task_group_sibling() {
    let start = Instant::now();

    async fn _fail_soon() -> Result<(), &'static str> {
        tokio::time::sleep(Duration::from_millis(50)).await;
        Err("cancel siblings")
    }

    let result = tokio::try_join!(
        async {
            throws_test::SleepMs(60000)
                .await
                .map_err(|_| "sleep failed")
        },
        _fail_soon(),
    );

    assert_eq!(result.unwrap_err(), "cancel siblings");
    _assert_fast_cancellation(start);
}

#[tokio::test]
async fn test_cancellation_async_cancel_via_asyncio_timeout() {
    let start = Instant::now();
    let result = tokio::time::timeout(Duration::from_millis(50), throws_test::SleepMs(60000)).await;
    assert!(result.is_err());

    _assert_fast_cancellation(start);
}
