#[test]
fn test_main_root_imports_cleanly() {
    use baml_sdk as _;
}

#[test]
fn test_main_namespaces_reachable_via_explicit_import() {
    let _ = baml_sdk::ipsum::ClassifySentiment_sync;
    let _ = baml_sdk::lorem::ExtractResume_sync;
}

#[test]
fn test_main_lorem_resume_class_shape() {
    use baml_sdk::lorem::Resume;

    let _ = Resume {
        name: "Ada".to_string(),
        email: None,
    };
}

#[test]
fn test_main_lorem_streaming_doc_class_shape() {
    use baml_sdk::lorem::StreamingDoc;

    let _ = StreamingDoc {
        title: "t".to_string(),
        body: None,
        word_count: None,
    };
}

#[test]
fn test_main_ipsum_sentiment_enum_shape() {
    use baml_sdk::ipsum::Sentiment;

    match Sentiment::POSITIVE {
        Sentiment::POSITIVE | Sentiment::NEGATIVE | Sentiment::NEUTRAL => {}
    }
}

#[test]
fn test_main_extract_resume_factory_bindings() {
    use baml_sdk::lorem;

    let _ = lorem::ExtractResume_sync;
    let _ = lorem::ExtractResume;
}

#[test]
fn test_main_extract_resume_spec_and_stream_bindings() {
    use baml_sdk::lorem;

    let _ = lorem::ExtractResume_spec_sync;
    let _ = lorem::ExtractResume_spec;
    let _ = lorem::ExtractResume_stream_sync;
    let _ = lorem::ExtractResume_stream;
    let _ = lorem::ExtractResume_stream_with_sync;
    let _ = lorem::ExtractResume_stream_with;
}

#[test]
fn test_main_streaming_extract_factory_bindings() {
    use baml_sdk::lorem;

    let _ = lorem::StreamingExtract_sync;
    let _ = lorem::StreamingExtract;
}

#[test]
fn test_main_streaming_extract_spec_and_stream_bindings() {
    use baml_sdk::lorem;

    let _ = lorem::StreamingExtract_spec_sync;
    let _ = lorem::StreamingExtract_spec;
    let _ = lorem::StreamingExtract_stream_sync;
    let _ = lorem::StreamingExtract_stream;
}

#[test]
fn test_main_classify_sentiment_factory_bindings() {
    use baml_sdk::ipsum;

    let _ = ipsum::ClassifySentiment_sync;
    let _ = ipsum::ClassifySentiment;
}

#[test]
fn test_main_spec_replaces_prompt_parse_and_request_companions() {
    use baml_sdk::{
        baml::http::Request,
        lorem::{ExtractResume_spec_sync, Resume},
    };

    let spec = ExtractResume_spec_sync("Ada Lovelace".to_string()).unwrap();
    let prompt = spec.prompt_sync().unwrap();
    let rendered = prompt.text_sync().unwrap();
    assert!(rendered.contains("Ada Lovelace"));
    assert_eq!(prompt.text_sync().unwrap(), rendered);

    let parsed: Resume = spec
        .parse_sync(r#"{"name":"Ada Lovelace","email":null}"#.to_string())
        .unwrap();
    assert_eq!(parsed.name, "Ada Lovelace");
    assert_eq!(parsed.email, None);

    let request: Request = spec.build_request_sync().unwrap();
    assert_eq!(request.method, "POST");
    assert!(!request.body.is_empty());
}

#[test]
fn test_main_replay_server_namespace_bindings() {
    use baml_sdk::replay;

    let _ = replay::replay_serve_until_shutdown_sync;
    let _ = replay::replay_serve_until_shutdown;
    let _ = replay::replay_serve_detached_sync;
    let _ = replay::replay_serve_detached;
}

