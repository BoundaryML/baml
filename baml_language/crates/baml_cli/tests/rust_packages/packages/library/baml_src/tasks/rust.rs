use std::time::Duration;

use baml_library::{
    AnyError, Array, AsyncBaml, BamlStr, CallError, Func, Handle, Str, Throws, impls,
    is_cancelled,
    root::tasks::{Item, Rejected},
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
        let square = move || {
            std::thread::sleep(Duration::from_millis(1));
            x * x
        };
        Ok(baml.spawn_blocking(square).await)
    }

    async fn sleep_ms(baml: &mut AsyncBaml<'_>, ms: i64) -> Result<(), Throws> {
        let time = Duration::from_millis(ms as u64);
        baml.tokio_spawn(async move { tokio::time::sleep(time).await })
            .await;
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
