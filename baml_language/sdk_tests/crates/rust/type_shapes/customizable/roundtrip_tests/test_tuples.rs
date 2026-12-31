use baml_sdk::tuples::{
    IntStringIntStringIntStringIntStringIntStringIntStringIntTupleOrString as WideOrString,
    IntStringTupleOrString, IntStringTupleOrStringIntTuple, TupleBox, TupleHolder, TuplePairBox,
    WideTupleHolder, call_tuple_callback, make_pair, make_tuple_swapper, pair_first, pair_with,
    round_trip_holder, round_trip_nested, round_trip_optional_slot, round_trip_optional_tuple,
    round_trip_pair, round_trip_repeated, round_trip_single, round_trip_tuple_arms,
    round_trip_tuple_box, round_trip_tuple_list, round_trip_tuple_map, round_trip_tuple_or_string,
    round_trip_wide, round_trip_wide_holder, round_trip_wide_or_string, round_trip_wide20,
    swap_pair, throw_pair, tuple_generic_identity,
};

fn s(value: &str) -> String {
    value.to_string()
}

#[tokio::test]
async fn test_tuples_round_trip_pair() {
    assert_eq!(round_trip_pair((1, s("a"))).await.unwrap(), (1, s("a")));
}

#[tokio::test]
async fn test_tuples_round_trip_pair_async() {
    assert_eq!(round_trip_pair((2, s("b"))).await.unwrap(), (2, s("b")));
}

#[tokio::test]
async fn test_tuples_round_trip_single_and_repeated() {
    assert_eq!(round_trip_single((s("only"),)).await.unwrap(), (s("only"),));
    assert_eq!(round_trip_repeated((1, 2, 3)).await.unwrap(), (1, 2, 3));
}

#[tokio::test]
async fn test_tuples_round_trip_nested() {
    assert_eq!(
        round_trip_nested(((1, s("a")), true)).await.unwrap(),
        ((1, s("a")), true)
    );
}

#[tokio::test]
async fn test_tuples_round_trip_optional_slot_and_optional_tuple() {
    assert_eq!(
        round_trip_optional_slot((1, None)).await.unwrap(),
        (1, None)
    );
    assert_eq!(
        round_trip_optional_slot((1, Some(s("a")))).await.unwrap(),
        (1, Some(s("a")))
    );
    assert_eq!(round_trip_optional_tuple(None).await.unwrap(), None);
    assert_eq!(
        round_trip_optional_tuple(Some((2, s("b")))).await.unwrap(),
        Some((2, s("b")))
    );
}

type Wide = (
    i64,
    String,
    i64,
    String,
    i64,
    String,
    i64,
    String,
    i64,
    String,
    i64,
    String,
    i64,
);

fn wide() -> Wide {
    (
        0,
        s("1"),
        2,
        s("3"),
        4,
        s("5"),
        6,
        s("7"),
        8,
        s("9"),
        10,
        s("11"),
        12,
    )
}

fn wide_parts(t: Wide) -> ([i64; 7], [String; 6]) {
    (
        [t.0, t.2, t.4, t.6, t.8, t.10, t.12],
        [t.1, t.3, t.5, t.7, t.9, t.11],
    )
}

#[tokio::test]
async fn test_tuples_round_trip_wide() {
    assert_wide_class_and_union().await;
    assert_wide20().await;
    let back = round_trip_wide(wide()).await.unwrap();
    assert_eq!(wide_parts(back), wide_parts(wide()));
}

async fn assert_wide20() {
    let twenty = (
        0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19,
    );
    let back = round_trip_wide20(twenty).await.unwrap();
    assert_eq!(
        [back.0, back.1, back.12, back.18, back.19],
        [0, 1, 12, 18, 19]
    );
}

async fn assert_wide_class_and_union() {
    let holder = WideTupleHolder {
        wide: wide(),
        label: s("w"),
    };
    let back = round_trip_wide_holder(&holder.clone()).await.unwrap();
    assert_eq!(back.label, "w");
    assert_eq!(wide_parts(back.wide), wide_parts(wide()));

    let WideOrString::IntStringIntStringIntStringIntStringIntStringIntStringIntTuple(back) =
        round_trip_wide_or_string(wide()).await.unwrap()
    else {
        panic!("expected the wide tuple arm");
    };
    assert_eq!(wide_parts(back), wide_parts(wide()));
    let WideOrString::String(back) = round_trip_wide_or_string(s("s")).await.unwrap() else {
        panic!("expected the string arm");
    };
    assert_eq!(back, "s");
}

async fn assert_generic_slots() {
    assert_eq!(pair_with(s("x"), 1).await.unwrap(), (s("x"), 1));
    assert_eq!(
        pair_with((true, s("y")), 2).await.unwrap(),
        ((true, s("y")), 2)
    );
}

#[tokio::test]
async fn test_tuples_cross_by_copy() {
    let mut host = make_pair(1, s("a")).await.unwrap();
    let original = host.clone();
    host.0 = 99;
    assert_eq!(round_trip_pair(original).await.unwrap(), (1, s("a")));
    assert_eq!(round_trip_pair(host).await.unwrap(), (99, s("a")));
}

#[tokio::test]
async fn test_tuples_round_trip_containers() {
    assert_eq!(
        round_trip_tuple_list(vec![(s("a"), 1), (s("b"), 2)])
            .await
            .unwrap(),
        vec![(s("a"), 1), (s("b"), 2)]
    );
    let map = baml_sdk::baml_bridge::Map::from_iter([(s("k"), (1, true))]);
    assert_eq!(round_trip_tuple_map(map.clone()).await.unwrap(), map);
}

#[tokio::test]
async fn test_tuples_round_trip_union_arms() {
    assert_eq!(
        round_trip_tuple_or_string((1, s("a"))).await.unwrap(),
        IntStringTupleOrString::IntStringTuple((1, s("a")))
    );
    assert_eq!(
        round_trip_tuple_or_string(s("s")).await.unwrap(),
        IntStringTupleOrString::String(s("s"))
    );
    assert_eq!(
        round_trip_tuple_arms((1, s("a"))).await.unwrap(),
        IntStringTupleOrStringIntTuple::IntStringTuple((1, s("a")))
    );
    assert_eq!(
        round_trip_tuple_arms((s("a"), 1)).await.unwrap(),
        IntStringTupleOrStringIntTuple::StringIntTuple((s("a"), 1))
    );
}

#[tokio::test]
async fn test_tuples_round_trip_class_fields() {
    let holder = TupleHolder {
        pair: (1, s("a")),
        nested: ((2, s("b")), false),
        maybe: Some((3, None)),
        pairs: vec![(s("c"), 4)],
    };
    assert_eq!(round_trip_holder(&holder).await.unwrap(), holder);
}

#[tokio::test]
async fn test_tuples_round_trip_generic_argument() {
    assert_generic_slots().await;
    let boxed = TupleBox::<(i64, String)> { value: (1, s("a")) };
    assert_eq!(round_trip_tuple_box(&boxed).await.unwrap(), boxed);
}

#[tokio::test]
async fn test_tuples_make_swap_and_index() {
    assert_eq!(make_pair(1, s("a")).await.unwrap(), (1, s("a")));
    assert_eq!(swap_pair((1, s("a"))).await.unwrap(), (s("a"), 1));
    assert_eq!(pair_first((7, s("a"))).await.unwrap(), 7);
    assert_eq!(
        round_trip_pair(make_pair(2, s("b")).await.unwrap())
            .await
            .unwrap(),
        (2, s("b"))
    );
}

#[tokio::test]
async fn test_tuples_host_callback_args_and_results() {
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let record = std::sync::Arc::clone(&seen);
    let swapped = call_tuple_callback(
        move |t: (i64, String)| {
            record.lock().unwrap().push(t.clone());
            (t.1, t.0)
        },
        (1, s("a")),
    )
    .await
    .unwrap();
    assert_eq!(swapped, (s("a"), 1));
    assert_eq!(*seen.lock().unwrap(), vec![(1, s("a"))]);

    let swapped = call_tuple_callback(|t: (i64, String)| async move { (t.1, t.0) }, (2, s("b")))
        .await
        .unwrap();
    assert_eq!(swapped, (s("b"), 2));
}

#[tokio::test]
async fn test_tuples_thrown_value() {
    let error = throw_pair((1, s("a"))).await.unwrap_err();
    let baml_sdk::baml_bridge::Error::Thrown { value, .. } = error else {
        panic!("expected the thrown tuple, got {error}");
    };
    assert_eq!(*value, (1, s("a")));
}

#[tokio::test]
async fn test_tuples_reflected_type_token() {
    assert_eq!(
        tuple_generic_identity::<(i64, String)>((1, s("a")))
            .await
            .unwrap(),
        (1, s("a"))
    );
}

#[tokio::test]
async fn test_tuples_method_round_trip() {
    let pair_box = TuplePairBox { a: 1, b: s("a") };
    assert_eq!(pair_box.as_pair().await.unwrap(), (1, s("a")));
    assert_eq!(
        pair_box.with_pair((2, s("b"))).await.unwrap(),
        TuplePairBox { a: 2, b: s("b") }
    );
    assert_eq!(
        TuplePairBox::from_pair((3, s("c"))).await.unwrap(),
        TuplePairBox { a: 3, b: s("c") }
    );

    assert_eq!(pair_box.as_pair().await.unwrap(), (1, s("a")));
    assert_eq!(
        pair_box.with_pair((4, s("d"))).await.unwrap(),
        TuplePairBox { a: 4, b: s("d") }
    );
    assert_eq!(
        TuplePairBox::from_pair((5, s("e"))).await.unwrap(),
        TuplePairBox { a: 5, b: s("e") }
    );
}

#[tokio::test]
async fn test_tuples_function_handle_round_trip() {
    let swap = make_tuple_swapper().await.unwrap();
    assert_eq!(swap.call_sync(((1, s("a")),)).unwrap(), (s("a"), 1));
    assert_eq!(swap.call_sync(((2, s("b")),)).unwrap(), (s("b"), 2));
}
