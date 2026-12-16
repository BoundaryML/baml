#![forbid(unsafe_code)]

use std::time::Duration;

use baml_bindings::{
    Array, AsyncCx, AsyncGcThrow, AsyncPanic, AsyncRoot, AttemptOutcome, Call0Error, Func, Gc,
    Panic, RetryError, Root, Str,
};

pub struct Functions;

impl baml_bindings::Functions for Functions {
    async fn retry_with_backoff<'s>(
        cx: &mut AsyncCx<'s>,
        max_attempts: i64,
        delay_ms: i64,
        op: AsyncRoot<'s, Func<(), Str>>,
    ) -> Result<
        AsyncRoot<'s, AttemptOutcome::Instance>,
        AsyncGcThrow<'s, AsyncRoot<'s, RetryError::Instance>>,
    > {
        let limit = max_attempts.max(1);
        let delay = Duration::from_millis(delay_ms.max(0) as u64);

        for attempt in 1..=limit {
            match cx.call0(&op).await {
                Ok(val) => {
                    let value = cx.with_gc(|agc| agc.str(&val).to_owned());
                    let outcome = cx.with_gc(|agc| {
                        agc.alloc_async(AttemptOutcome::Owned {
                            value,
                            attempts: attempt,
                        })
                    });
                    return Ok(outcome);
                }
                Err(Call0Error::Thrown(_)) if attempt < limit => {
                    if !delay.is_zero() {
                        cx.tokio_spawn(async move {
                            baml_bindings::sleep(delay).await;
                        })
                        .await;
                    }
                }
                Err(Call0Error::Thrown(_)) => {
                    let err = cx.with_gc(|agc| {
                        agc.alloc_async(RetryError::Owned {
                            message: format!("callback failed on all {attempt} attempt(s)"),
                            attempts: attempt,
                        })
                    });
                    return Err(AsyncGcThrow::Error(err));
                }
                Err(Call0Error::Cancelled) => {
                    let err = cx.with_gc(|agc| {
                        agc.alloc_async(RetryError::Owned {
                            message: "callback cancelled".to_owned(),
                            attempts: attempt,
                        })
                    });
                    return Err(AsyncGcThrow::Error(err));
                }
                Err(Call0Error::Failed) => {
                    let err = cx.with_gc(|agc| {
                        agc.alloc_async(RetryError::Owned {
                            message: "failed to invoke BAML callback".to_owned(),
                            attempts: attempt,
                        })
                    });
                    return Err(AsyncGcThrow::Error(err));
                }
            }
        }

        unreachable!("limit >= 1 always exits inside the loop")
    }

    async fn collect_steps<'s>(
        cx: &mut AsyncCx<'s>,
        limit: i64,
        next_step: AsyncRoot<'s, Func<(), Str>>,
    ) -> Result<AsyncRoot<'s, Array<Str>>, AsyncPanic<'s>> {
        let mut results = Vec::new();
        for _ in 0..limit.max(0) {
            match cx.call0(&next_step).await {
                Ok(item) => {
                    let text = cx.with_gc(|agc| agc.str(&item).to_owned());
                    if text.is_empty() {
                        break;
                    }
                    results.push(text);
                }
                Err(_) => break,
            }
        }
        let arr = cx.with_gc(|agc| agc.alloc_async(results));
        Ok(arr)
    }

    fn append_tags<'s>(
        gc: &mut Gc<'s>,
        xs: Root<'s, Array<Str>>,
        prefix: Root<'s, Str>,
        count: i64,
    ) -> Result<(), Panic<'s>> {
        let prefix = gc.str(&prefix).to_owned();
        for i in 0..count.max(0) {
            xs.push_owned(gc, format!("{prefix}-{i}"));
        }
        Ok(())
    }
}
