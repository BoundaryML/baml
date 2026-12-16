use std::time::Duration;

use baml_pkg_callbacks::{
    AnyError, Array, AsyncBaml, Baml, BamlStr, CallError, Func, Handle, Str, Throws, impls,
    root::{AttemptOutcome, RetryError},
};

baml_pkg_callbacks::link!(pub struct Package);

impl impls::root::Namespace for Package {
    async fn retry_with_backoff<'s>(
        baml: &mut AsyncBaml<'s>,
        max_attempts: i64,
        delay_ms: i64,
        op: Handle<'s, Func<(), Str, AnyError>>,
    ) -> Result<AttemptOutcome, Throws<RetryError>> {
        let delay = Duration::from_millis(delay_ms.max(0) as u64);
        let mut attempts = 1;
        loop {
            match baml.call(&op, ()).await {
                Ok(value) => return Ok(AttemptOutcome { value, attempts }),
                Err(CallError::Panic(panic)) => return Err(panic.into()),
                Err(_) if attempts >= max_attempts => {
                    let message = format!("the callback failed {attempts} times").into();
                    return Err(RetryError { message, attempts }.into());
                }
                Err(_) => {
                    let sleep = async move { tokio::time::sleep(delay).await };
                    baml.tokio_spawn(sleep).await;
                }
            }
            attempts += 1;
        }
    }

    async fn collect_steps<'s>(
        baml: &mut AsyncBaml<'s>,
        limit: i64,
        next_step: Handle<'s, Func<(), Str>>,
    ) -> Result<Vec<BamlStr>, Throws> {
        let mut steps = Vec::new();
        for _ in 0..limit {
            let step = baml.call(&next_step, ()).await?;
            if step.is_empty() {
                break;
            }
            steps.push(step);
        }
        Ok(steps)
    }

    fn append_tags<'s>(
        baml: &mut Baml<'s>,
        xs: Handle<'s, Array<Str>>,
        prefix: BamlStr,
        count: i64,
    ) {
        for i in 0..count {
            baml.get_mut(&xs).push(format!("{prefix}-{i}").into());
        }
    }
}
