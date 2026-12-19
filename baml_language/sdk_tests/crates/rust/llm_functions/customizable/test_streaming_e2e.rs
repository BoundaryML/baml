use crate::replay_harness::{replay_server, replay_server_async};

#[test]
fn test_streaming_e2e_stream() {
    use baml_sdk::lorem::stream_e2e_extract_stream_sync;

    replay_server("replay_extract_string", || {
        let stream =
            stream_e2e_extract_stream_sync("ignored-by-replay-server".to_string()).unwrap();
        let mut results = 0;
        while let Some(v) = stream.next_sync().unwrap() {
            results += 1;
            let _: String = v;
            assert!(results < 10_000, "stream.next() failed to terminate");
        }
        assert!(
            results >= 10,
            "expected stream.next() to yield at least 10 partials"
        );
        let _: String = stream.final_sync().unwrap();
    });
}

#[tokio::test]
async fn test_streaming_e2e_stream_async() {
    use baml_sdk::lorem::stream_e2e_extract_stream;

    replay_server_async("replay_extract_string", async {
        let stream = stream_e2e_extract_stream("ignored-by-replay-server".to_string())
            .await
            .unwrap();
        let mut results = 0;
        while let Some(v) = stream.next().await.unwrap() {
            results += 1;
            let _: String = v;
            assert!(results < 10_000, "stream.next() failed to terminate");
        }
        assert!(
            results >= 10,
            "expected stream.next() to yield at least 10 partials"
        );
        let _: String = stream.final_().await.unwrap();
    })
    .await;
}

#[test]
fn test_streaming_e2e_stream_collect_in_baml() {
    use baml_sdk::lorem::{StreamE2ECollectResult, stream_e2e_collect_sync};

    replay_server("replay_extract_string", || {
        let result: StreamE2ECollectResult =
            stream_e2e_collect_sync("ignored-by-replay-server".to_string()).unwrap();
        assert!(
            result.next_calls.len() >= 10,
            "expected at least 10 collected partials"
        );
        for item in result.next_calls {
            let _: String = item;
        }
        let _: String = result.final_call;
    });
}

#[test]
fn test_streaming_e2e_stream_doc() {
    use baml_sdk::lorem::{StreamingDoc, stream_e2e_extract_doc_stream_sync};

    replay_server("replay_extract_doc", || {
        let stream =
            stream_e2e_extract_doc_stream_sync("ignored-by-replay-server".to_string()).unwrap();
        let mut results = 0;
        while let Some(v) = stream.next_sync().unwrap() {
            results += 1;
            let _: &StreamingDoc = &v;
            assert!(results < 10_000, "stream.next() failed to terminate");
        }
        assert!(
            results >= 10,
            "expected stream.next() to yield at least 10 partials"
        );
        let _: StreamingDoc = stream.final_sync().unwrap();
    });
}

#[tokio::test]
async fn test_streaming_e2e_stream_doc_async() {
    use baml_sdk::lorem::{StreamingDoc, stream_e2e_extract_doc_stream};

    replay_server_async("replay_extract_doc", async {
        let stream = stream_e2e_extract_doc_stream("ignored-by-replay-server".to_string())
            .await
            .unwrap();
        let mut results = 0;
        while let Some(v) = stream.next().await.unwrap() {
            results += 1;
            let _: &StreamingDoc = &v;
            assert!(results < 10_000, "stream.next() failed to terminate");
        }
        assert!(
            results >= 10,
            "expected stream.next() to yield at least 10 partials"
        );
        let _: StreamingDoc = stream.final_().await.unwrap();
    })
    .await;
}

#[test]
fn test_streaming_e2e_stream_doc_collect_in_baml() {
    use baml_sdk::lorem::{StreamingDoc, stream_e2e_collect_doc_sync};

    replay_server("replay_extract_doc", || {
        let result: StreamingDoc =
            stream_e2e_collect_doc_sync("ignored-by-replay-server".to_string()).unwrap();
        let _ = result.title;
    });
}
