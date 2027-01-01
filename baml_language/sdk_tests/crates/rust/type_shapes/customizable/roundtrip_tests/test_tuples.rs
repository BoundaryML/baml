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
use baml_sdk::{ListRef, MapRef, TupleRef};

fn pair(a: i64, b: &str) -> TupleRef<(i64, String)> {
    TupleRef::<(i64, String)>::new((a, b)).unwrap()
}

fn s(value: &str) -> String {
    value.to_string()
}

#[tokio::test]
async fn test_tuples_round_trip_pair() {
    let p = pair(1, "a");
    let got = round_trip_pair(&p).await.unwrap();
    assert_eq!(got, p);
    assert_eq!(got.get_0().unwrap(), 1);
    assert_eq!(got.get_1().unwrap(), "a");
}

#[tokio::test]
async fn test_tuples_round_trip_pair_async() {
    let p = pair(2, "b");
    let got = round_trip_pair(&p).await.unwrap();
    assert_eq!(got, p);
    assert_eq!(got.get_0().unwrap(), 2);
    assert_eq!(got.get_1().unwrap(), "b");
}

#[tokio::test]
async fn test_tuples_round_trip_single_and_repeated() {
    let single = TupleRef::<(String,)>::new(("only",)).unwrap();
    let got_single = round_trip_single(&single).await.unwrap();
    assert_eq!(got_single, single);
    assert_eq!(got_single.get_0().unwrap(), "only");

    let repeated = TupleRef::<(i64, i64, i64)>::new((1, 2, 3)).unwrap();
    let got_rep = round_trip_repeated(&repeated).await.unwrap();
    assert_eq!(got_rep, repeated);
    assert_eq!(
        (
            got_rep.get_0().unwrap(),
            got_rep.get_1().unwrap(),
            got_rep.get_2().unwrap()
        ),
        (1, 2, 3)
    );
}

#[tokio::test]
async fn test_tuples_round_trip_nested() {
    let inner = pair(1, "a");
    let nested = TupleRef::<(TupleRef<(i64, String)>, bool)>::new((&inner, true)).unwrap();
    let got = round_trip_nested(&nested).await.unwrap();
    assert_eq!(got, nested);
    assert_eq!(got.get_0().unwrap(), inner);
    assert!(got.get_1().unwrap());
}

#[tokio::test]
async fn test_tuples_round_trip_optional_slot_and_optional_tuple() {
    let none_slot = TupleRef::<(i64, Option<String>)>::new((1, None::<&str>)).unwrap();
    let got_none = round_trip_optional_slot(&none_slot).await.unwrap();
    assert_eq!(got_none, none_slot);
    assert_eq!(got_none.get_0().unwrap(), 1);
    assert_eq!(got_none.get_1().unwrap(), None);

    let some_slot = TupleRef::<(i64, Option<String>)>::new((1, Some("a"))).unwrap();
    let got_some = round_trip_optional_slot(&some_slot).await.unwrap();
    assert_eq!(got_some, some_slot);
    assert_eq!(got_some.get_0().unwrap(), 1);
    assert_eq!(got_some.get_1().unwrap(), Some(s("a")));

    assert_eq!(round_trip_optional_tuple(None).await.unwrap(), None);
    let opt = pair(2, "b");
    assert_eq!(
        round_trip_optional_tuple(Some(&opt)).await.unwrap(),
        Some(opt)
    );
}

type Wide = TupleRef<(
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
)>;

fn wide() -> Wide {
    Wide::new((0, "1", 2, "3", 4, "5", 6, "7", 8, "9", 10, "11", 12)).unwrap()
}

fn wide_parts(t: &Wide) -> ([i64; 7], [String; 6]) {
    (
        [
            t.get_0().unwrap(),
            t.get_2().unwrap(),
            t.get_4().unwrap(),
            t.get_6().unwrap(),
            t.get_8().unwrap(),
            t.get_10().unwrap(),
            t.get_12().unwrap(),
        ],
        [
            t.get_1().unwrap(),
            t.get_3().unwrap(),
            t.get_5().unwrap(),
            t.get_7().unwrap(),
            t.get_9().unwrap(),
            t.get_11().unwrap(),
        ],
    )
}

#[tokio::test]
async fn test_tuples_round_trip_wide() {
    assert_wide_class_and_union().await;
    assert_wide20().await;
    let w = wide();
    let back = round_trip_wide(&w).await.unwrap();
    assert_eq!(back, w);
    assert_eq!(wide_parts(&back), wide_parts(&w));
}

async fn assert_wide20() {
    let twenty = TupleRef::<(
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
    )>::new((
        0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19,
    ))
    .unwrap();
    let back = round_trip_wide20(&twenty).await.unwrap();
    assert_eq!(back, twenty);
    assert_eq!(
        [
            back.get_0().unwrap(),
            back.get_1().unwrap(),
            back.get_12().unwrap(),
            back.get_18().unwrap(),
            back.get_19().unwrap(),
        ],
        [0, 1, 12, 18, 19]
    );
}

async fn assert_wide_class_and_union() {
    let w = wide();
    let holder = WideTupleHolder::new(&w, "w").unwrap();
    let back = round_trip_wide_holder(&holder).await.unwrap();
    assert_eq!(back, holder);
    assert_eq!(back.label().unwrap(), "w");
    assert_eq!(wide_parts(&back.wide().unwrap()), wide_parts(&w));

    let WideOrString::IntStringIntStringIntStringIntStringIntStringIntStringIntTuple(back) =
        round_trip_wide_or_string(w.clone()).await.unwrap()
    else {
        panic!("expected the wide tuple arm");
    };
    assert_eq!(back, w);
    assert_eq!(wide_parts(&back), wide_parts(&w));
    let WideOrString::String(back) = round_trip_wide_or_string(s("s")).await.unwrap() else {
        panic!("expected the string arm");
    };
    assert_eq!(back, "s");
}

async fn assert_generic_slots() {
    let p1 = pair_with(s("x"), 1).await.unwrap();
    assert_eq!(p1.get_0().unwrap(), "x");
    assert_eq!(p1.get_1().unwrap(), 1);

    let inner = TupleRef::<(bool, String)>::new((true, "y")).unwrap();
    let p2 = pair_with(inner.clone(), 2).await.unwrap();
    assert_eq!(p2.get_0().unwrap(), inner);
    assert_eq!(p2.get_1().unwrap(), 2);
}

#[tokio::test]
async fn test_tuples_cross_by_copy() {
    // Under Bridge3 Format v7, tuples cross as immutable live `TupleRef`
    // handles rather than mutable copied Rust tuples.
    let host = make_pair(1, s("a")).await.unwrap();
    assert_eq!(round_trip_pair(&host).await.unwrap(), host);
    assert_eq!(host.get_0().unwrap(), 1);
    assert_eq!(host.get_1().unwrap(), "a");
}

#[tokio::test]
async fn test_tuples_round_trip_containers() {
    let t1 = TupleRef::<(String, i64)>::new(("a", 1)).unwrap();
    let t2 = TupleRef::<(String, i64)>::new(("b", 2)).unwrap();
    let list = ListRef::<TupleRef<(String, i64)>>::new([&t1, &t2]).unwrap();
    let got_list = round_trip_tuple_list(&list).await.unwrap();
    assert_eq!(got_list, list);
    assert_eq!(got_list.slice(0, 2).unwrap(), vec![t1, t2]);

    let tv = TupleRef::<(i64, bool)>::new((1, true)).unwrap();
    let map = MapRef::<String, TupleRef<(i64, bool)>>::new([("k", &tv)]).unwrap();
    let got_map = round_trip_tuple_map(&map).await.unwrap();
    assert_eq!(got_map, map);
    assert_eq!(got_map.get("k").unwrap(), Some(tv));
}

#[tokio::test]
async fn test_tuples_round_trip_union_arms() {
    let p = pair(1, "a");
    assert_eq!(
        round_trip_tuple_or_string(p.clone()).await.unwrap(),
        IntStringTupleOrString::IntStringTuple(p.clone())
    );
    assert_eq!(
        round_trip_tuple_or_string(s("s")).await.unwrap(),
        IntStringTupleOrString::String(s("s"))
    );
    assert_eq!(
        round_trip_tuple_arms(p.clone()).await.unwrap(),
        IntStringTupleOrStringIntTuple::IntStringTuple(p)
    );
    let rev = TupleRef::<(String, i64)>::new(("a", 1)).unwrap();
    assert_eq!(
        round_trip_tuple_arms(rev.clone()).await.unwrap(),
        IntStringTupleOrStringIntTuple::StringIntTuple(rev)
    );
}

#[tokio::test]
async fn test_tuples_round_trip_class_fields() {
    let p = pair(1, "a");
    let nested_inner = pair(2, "b");
    let nested = TupleRef::<(TupleRef<(i64, String)>, bool)>::new((&nested_inner, false)).unwrap();
    let maybe = TupleRef::<(i64, Option<String>)>::new((3, None::<&str>)).unwrap();
    let pairs_item = TupleRef::<(String, i64)>::new(("c", 4)).unwrap();
    let pairs = ListRef::<TupleRef<(String, i64)>>::new([&pairs_item]).unwrap();
    let holder = TupleHolder::new(&p, &nested, Some(&maybe), &pairs).unwrap();
    assert_eq!(round_trip_holder(&holder).await.unwrap(), holder);
}

#[tokio::test]
async fn test_tuples_round_trip_generic_argument() {
    assert_generic_slots().await;
    let boxed = TupleBox::<TupleRef<(i64, String)>>::new(pair(1, "a")).unwrap();
    assert_eq!(round_trip_tuple_box(&boxed).await.unwrap(), boxed);
}

#[tokio::test]
async fn test_tuples_make_swap_and_index() {
    let made = make_pair(1, s("a")).await.unwrap();
    assert_eq!(made.get_0().unwrap(), 1);
    assert_eq!(made.get_1().unwrap(), "a");

    let swapped = swap_pair(&pair(1, "a")).await.unwrap();
    assert_eq!(swapped.get_0().unwrap(), "a");
    assert_eq!(swapped.get_1().unwrap(), 1);

    assert_eq!(pair_first(&pair(7, "a")).await.unwrap(), 7);

    let made2 = make_pair(2, s("b")).await.unwrap();
    assert_eq!(round_trip_pair(&made2).await.unwrap(), made2);
}

#[tokio::test]
async fn test_tuples_host_callback_args_and_results() {
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let record = std::sync::Arc::clone(&seen);
    let swapped = call_tuple_callback(
        move |t: TupleRef<(i64, String)>| {
            let a = t.get_0().unwrap();
            let b = t.get_1().unwrap();
            record.lock().unwrap().push((a, b.clone()));
            TupleRef::<(String, i64)>::new((b, a)).unwrap()
        },
        &pair(1, "a"),
    )
    .await
    .unwrap();
    assert_eq!(swapped.get_0().unwrap(), "a");
    assert_eq!(swapped.get_1().unwrap(), 1);
    assert_eq!(*seen.lock().unwrap(), vec![(1, s("a"))]);

    let swapped = call_tuple_callback(
        |t: TupleRef<(i64, String)>| async move {
            let a = t.get_0().unwrap();
            let b = t.get_1().unwrap();
            TupleRef::<(String, i64)>::new((b, a)).unwrap()
        },
        &pair(2, "b"),
    )
    .await
    .unwrap();
    assert_eq!(swapped.get_0().unwrap(), "b");
    assert_eq!(swapped.get_1().unwrap(), 2);
}

#[tokio::test]
async fn test_tuples_thrown_value() {
    let p = pair(1, "a");
    let error = throw_pair(&p).await.unwrap_err();
    let baml_sdk::baml_bridge::Error::Thrown { value, .. } = error else {
        panic!("expected the thrown tuple, got {error}");
    };
    assert_eq!(*value, p);
}

#[tokio::test]
async fn test_tuples_reflected_type_token() {
    let p = pair(1, "a");
    assert_eq!(
        tuple_generic_identity::<TupleRef<(i64, String)>>(p.clone())
            .await
            .unwrap(),
        p
    );
}

#[tokio::test]
async fn test_tuples_method_round_trip() {
    let pair_box = TuplePairBox::new(1, "a").unwrap();
    let as_p = pair_box.as_pair().await.unwrap();
    assert_eq!(as_p.get_0().unwrap(), 1);
    assert_eq!(as_p.get_1().unwrap(), "a");

    let with_p = pair_box.with_pair(&pair(2, "b")).await.unwrap();
    assert_eq!(with_p.a().unwrap(), 2);
    assert_eq!(with_p.b().unwrap(), "b");

    let from_p = TuplePairBox::from_pair(&pair(3, "c")).await.unwrap();
    assert_eq!(from_p.a().unwrap(), 3);
    assert_eq!(from_p.b().unwrap(), "c");

    let as_p2 = pair_box.as_pair().await.unwrap();
    assert_eq!(as_p2.get_0().unwrap(), 1);
    assert_eq!(as_p2.get_1().unwrap(), "a");

    let with_p2 = pair_box.with_pair(&pair(4, "d")).await.unwrap();
    assert_eq!(with_p2.a().unwrap(), 4);
    assert_eq!(with_p2.b().unwrap(), "d");

    let from_p2 = TuplePairBox::from_pair(&pair(5, "e")).await.unwrap();
    assert_eq!(from_p2.a().unwrap(), 5);
    assert_eq!(from_p2.b().unwrap(), "e");
}

#[tokio::test]
async fn test_tuples_function_handle_round_trip() {
    let swap = make_tuple_swapper().await.unwrap();
    let r1 = swap.call_sync((pair(1, "a"),)).unwrap();
    assert_eq!(r1.get_0().unwrap(), "a");
    assert_eq!(r1.get_1().unwrap(), 1);

    let r2 = swap.call_sync((pair(2, "b"),)).unwrap();
    assert_eq!(r2.get_0().unwrap(), "b");
    assert_eq!(r2.get_1().unwrap(), 2);
}
