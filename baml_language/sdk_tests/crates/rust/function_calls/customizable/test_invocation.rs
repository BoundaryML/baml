//! BEP-81 conformance through the public generated SDK.
use baml_sdk::baml::spawn::CancelToken;
use baml_sdk::baml_bridge::OptionalArg::Unset;
use baml_sdk::host_callable_tests as baml;
use baml_sdk::{BamlOptions, ListRef, hello_world, hello_world_with_options};

fn to_vec<T: baml_sdk::baml_bridge::codec::Decode>(list: ListRef<T>) -> Vec<T> {
    let len = list.len().unwrap();
    list.slice(0, len).unwrap()
}

mod invocation_options {
    use super::*;
    #[tokio::test]
    async fn test_four_call_forms() {
        let options = BamlOptions::new().timeout_ms(1000);
        assert_eq!(
            to_vec(
                baml_sdk::optional_args_probe(1, Unset, Unset)
                    .await
                    .unwrap()
            ),
            vec![Some(1), Some(5), Some(99)]
        );
        assert_eq!(
            to_vec(
                baml_sdk::optional_args_probe(1, Some(7), Unset)
                    .await
                    .unwrap()
            ),
            vec![Some(1), Some(7), Some(99)]
        );
        assert_eq!(
            to_vec(
                baml_sdk::optional_args_probe_with_options(1, Unset, Unset, &options)
                    .await
                    .unwrap()
            ),
            vec![Some(1), Some(5), Some(99)]
        );
        assert_eq!(
            to_vec(
                baml_sdk::optional_args_probe_with_options(1, Some(7), Unset, &options)
                    .await
                    .unwrap()
            ),
            vec![Some(1), Some(7), Some(99)]
        );
    }
    #[tokio::test]
    async fn test_four_call_forms_async() {
        let options = BamlOptions::new().timeout_ms(1000);
        assert_eq!(
            to_vec(
                baml_sdk::optional_args_probe(1, Unset, Unset)
                    .await
                    .unwrap()
            ),
            vec![Some(1), Some(5), Some(99)]
        );
        assert_eq!(
            to_vec(
                baml_sdk::optional_args_probe(1, Some(7), Unset)
                    .await
                    .unwrap()
            ),
            vec![Some(1), Some(7), Some(99)]
        );
        assert_eq!(
            to_vec(
                baml_sdk::optional_args_probe_with_options(1, Unset, Unset, &options)
                    .await
                    .unwrap()
            ),
            vec![Some(1), Some(5), Some(99)]
        );
        assert_eq!(
            to_vec(
                baml_sdk::optional_args_probe_with_options(1, Some(7), Unset, &options)
                    .await
                    .unwrap()
            ),
            vec![Some(1), Some(7), Some(99)]
        );
    }
    #[tokio::test]
    async fn test_empty_controls() {
        assert_eq!(hello_world().await.unwrap(), "hello world");
        assert_eq!(
            hello_world_with_options(BamlOptions::default())
                .await
                .unwrap(),
            "hello world"
        );
    }
    #[tokio::test]
    async fn test_omitted_argument_is_not_null() {
        assert_eq!(
            to_vec(
                baml_sdk::optional_args_probe_with_options(1, None, Unset, BamlOptions::default())
                    .await
                    .unwrap()
            ),
            vec![Some(1), None, Some(99)]
        );
    }
    #[tokio::test]
    async fn test_invalid_timeout_rejected() {
        assert!(
            hello_world_with_options(BamlOptions::new().timeout_ms(2147483648))
                .await
                .is_err()
        );
    }
    #[tokio::test]
    async fn test_timeout_upper_bound_accepted() {
        assert_eq!(
            hello_world_with_options(BamlOptions::new().timeout_ms(2147483647))
                .await
                .unwrap(),
            "hello world"
        );
    }
}
mod invocation_surfaces {
    use super::*;
    #[tokio::test]
    async fn test_methods_accept_controls() {
        let value = baml_sdk::OptBox::make_with_options(1, Unset, BamlOptions::default())
            .await
            .unwrap();
        assert_eq!(
            to_vec(
                value
                    .probe_with_options(2, Unset, BamlOptions::default())
                    .await
                    .unwrap()
            ),
            vec![Some(8), Some(2), Some(5)]
        );
    }
    #[tokio::test]
    async fn test_methods_accept_controls_async() {
        let value = baml_sdk::OptBox::make_with_options(1, Unset, BamlOptions::default())
            .await
            .unwrap();
        assert_eq!(
            to_vec(
                value
                    .probe_with_options(2, Unset, BamlOptions::default())
                    .await
                    .unwrap()
            ),
            vec![Some(8), Some(2), Some(5)]
        );
    }
    #[tokio::test]
    async fn test_returned_callable_accepts_controls() {
        let add = baml::make_adder(3).await.unwrap();
        assert_eq!(
            add.call_sync_with_options((4,), BamlOptions::default())
                .unwrap(),
            7
        );
        let token = CancelToken::new().await.unwrap();
        assert_eq!(add.call_sync_with_options((4,), &token).unwrap(), 7);
    }
    #[tokio::test]
    async fn test_returned_callable_accepts_controls_async() {
        let add = baml::make_adder(3).await.unwrap();
        assert_eq!(
            add.call_with_options((4,), BamlOptions::default())
                .await
                .unwrap(),
            7
        );
    }
}
mod invocation_lifecycle {
    use super::*;
    #[tokio::test]
    async fn test_pre_cancelled_call_does_not_enter_callback() {
        let token = CancelToken::new().await.unwrap();
        token.cancel().await.unwrap();
        assert!(
            baml::call_int_callback_with_options(
                |_| -> i64 { panic!("must not dispatch") },
                1,
                &token
            )
            .await
            .is_err()
        );
    }
    #[tokio::test]
    async fn test_zero_timeout_does_not_enter_callback() {
        assert!(
            baml::call_int_callback_with_options(
                |_| -> i64 { panic!("must not dispatch") },
                1,
                BamlOptions::new().timeout_ms(0)
            )
            .await
            .is_err()
        );
    }
    #[tokio::test]
    async fn test_composite_token_observes_every_source() {
        for index in 0..2 {
            let sources = [
                CancelToken::new().await.unwrap(),
                CancelToken::new().await.unwrap(),
            ];
            let token = CancelToken::any(ListRef::new(sources.clone()).unwrap())
                .await
                .unwrap();
            sources[index].cancel().await.unwrap();
            assert!(token.is_cancelled().await.unwrap());
            assert!(!sources[1 - index].is_cancelled().await.unwrap());
            assert!(hello_world_with_options(&token).await.is_err());
        }
    }
    #[tokio::test]
    // SDK_PARITY_LINT(skip): Rust task scopes and lazy future cancellation are specific to Rust
    async fn test_unpolled_future_starts_nothing_rust_only() {
        let call = baml::call_int_callback_with_options(
            |_| -> i64 { panic!("unpolled future must not start") },
            1,
            BamlOptions::default(),
        );
        drop(call);
        assert_eq!(
            hello_world_with_options(BamlOptions::default())
                .await
                .unwrap(),
            "hello world"
        );
    }
}
