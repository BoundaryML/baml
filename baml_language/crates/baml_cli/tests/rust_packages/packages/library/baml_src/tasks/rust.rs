use std::time::Duration;

use baml_library::{
    AnyError, Array, AsyncBaml, BamlStr, CallError, Func, Handle, Str, Throws, impls, is_cancelled,
    root::tasks::{Item, Rejected},
    sleep, timeout,
};

use crate::Package;

impl impls::root::tasks::Namespace for Package {
    async fn each<'s>(
        baml: &mut AsyncBaml<'s>,
        items: Handle<'s, Array<Item>>,
        f: Handle<'s, Func<(Item,), Str, Rejected>>,
    ) -> Result<Vec<BamlStr>, Throws<Rejected>> {
        let mut names = Vec::new();
        while let Some(item) = baml
            .access(|baml| {
                let item = baml.get(&items).get(names.len())?;
                Some(baml.handle(item))
            })
            .await
        {
            names.push(baml.call(&f, (item,)).await?);
        }
        Ok(names)
    }

    async fn retry<'s>(
        baml: &mut AsyncBaml<'s>,
        times: i64,
        f: Handle<'s, Func<(i64,), i64, Rejected>>,
    ) -> Result<BamlStr, Throws> {
        let mut log = String::new();
        for i in 0..times {
            match baml.call(&f, (i,)).await {
                Ok(result) => return Ok(format!("{log}={result}").into()),
                Err(CallError::Error(error)) => log += &format!("{} ", error.reason),
                Err(CallError::Panic(panic)) => return Err(panic.into()),
            }
        }
        Ok(log.into())
    }

    async fn ignore_errors<'s>(
        baml: &mut AsyncBaml<'s>,
        f: Handle<'s, Func<(), (), AnyError>>,
    ) -> Result<bool, Throws> {
        match baml.call(&f, ()).await {
            Ok(()) => Ok(true),
            Err(CallError::Error(_)) => Ok(false),
            Err(CallError::Panic(panic)) => Err(panic.into()),
        }
    }

    async fn pass_on<'s>(
        baml: &mut AsyncBaml<'s>,
        f: Handle<'s, Func<(), i64, AnyError>>,
    ) -> Result<i64, Throws<AnyError>> {
        Ok(baml.call(&f, ()).await?)
    }

    async fn apply<'s>(
        baml: &mut AsyncBaml<'s>,
        f: Handle<'s, Func<(i64, Item), i64>>,
        count: i64,
    ) -> Result<i64, Throws> {
        let mut sum = 0;
        for i in 0..count {
            let item = baml.access(|baml| Item::new(baml, "x".into())).await;
            sum += baml.call(&f, (i, item)).await?;
        }
        Ok(sum)
    }

    async fn slow_square(baml: &mut AsyncBaml<'_>, x: i64) -> Result<i64, Throws> {
        let square = move || (0..x).map(|i| 2 * i + 1).sum();
        Ok(baml.spawn_blocking(square).await)
    }

    async fn sleep_ms(_baml: &mut AsyncBaml<'_>, ms: i64) -> Result<(), Throws> {
        sleep(Duration::from_millis(ms as u64)).await;
        Ok(())
    }

    async fn done_in_10_ms(_baml: &mut AsyncBaml<'_>, ms: i64) -> Result<bool, Throws> {
        let work = sleep(Duration::from_millis(ms as u64));
        Ok(timeout(Duration::from_millis(10), work).await.is_ok())
    }

    async fn sum_on_tokio(baml: &mut AsyncBaml<'_>, count: i64) -> Result<i64, Throws> {
        let (send, mut receive) = tokio::sync::mpsc::channel(1);
        let sender = baml.tokio_spawn(async move {
            for i in 0..count {
                send.send(i).await.expect("the receiver is still there");
            }
        });
        let receiver = baml.tokio_spawn(async move {
            let mut sum = 0;
            while let Some(i) = receive.recv().await {
                sum += i;
            }
            sum
        });
        sender.await;
        Ok(receiver.await)
    }

    async fn forgets_tokio_spawn(_baml: &mut AsyncBaml<'_>) -> Result<(), Throws> {
        tokio::time::sleep(Duration::ZERO).await;
        Ok(())
    }

    async fn was_cancelled(_baml: &mut AsyncBaml<'_>) -> Result<bool, Throws> {
        Ok(is_cancelled())
    }

    async fn add_all<'s>(
        baml: &mut AsyncBaml<'s>,
        into: Handle<'s, Array<Item>>,
        count: i64,
    ) -> Result<(), Throws> {
        for i in 0..count {
            baml.access(|baml| {
                let item = Item::new(baml, format!("item {i}").into());
                baml.get_mut(&into).push(&item);
            })
            .await;
        }
        Ok(())
    }
}
