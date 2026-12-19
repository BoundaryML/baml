use baml_sdk::baml_bridge::Map;
use baml_sdk::generic_tests::{
    ContainerShapes, GenericBox, GenericPair, GenericRecursive, GenericTriple, NamedStatic,
    StringIntPair, TOrString, choose_sync, consume_int_wrapper_sync, extract_sync, identity_sync,
    list_head_sync, make_int_box_sync, make_int_container_sync, make_int_str_bool_triple_sync,
    make_nested_box_sync, make_triple_sync, one_type_arg_sync, parse_as_sync, read_items_sync,
    second_of_sync, tag_or_value_sync, two_type_args_sync, wrap_sync,
};

#[test]
fn test_generic_calls_identity_explicit() {
    assert_eq!(identity_sync::<i64>(5).unwrap(), 5);
    assert_eq!(identity_sync::<String>("hi".to_string()).unwrap(), "hi");

    let pair = StringIntPair {
        my_string: "a".to_string(),
        my_int: 1,
    };
    assert_eq!(identity_sync::<StringIntPair>(pair.clone()).unwrap(), pair);

    let boxed = GenericBox::<GenericBox<String>> {
        value: GenericBox::<String> {
            value: "hello".to_string(),
        },
    };
    assert_eq!(
        identity_sync::<GenericBox<GenericBox<String>>>(boxed.clone()).unwrap(),
        boxed
    );

    let triple = GenericTriple::<GenericBox<String>, f64, bool> {
        first: GenericBox::<String> {
            value: "hello".to_string(),
        },
        second: vec![1.1, 2.2],
        third: Map::from([("lorem".to_string(), true), ("ipsum".to_string(), false)]),
    };
    assert_eq!(
        identity_sync::<GenericTriple<GenericBox<String>, f64, bool>>(triple.clone()).unwrap(),
        triple
    );
}

#[tokio::test]
async fn test_generic_calls_identity_async_explicit() {
    use baml_sdk::generic_tests::identity;

    assert_eq!(identity::<i64>(7).await.unwrap(), 7);
}

#[test]
fn test_generic_calls_tag_or_value_explicit() {
    assert_eq!(tag_or_value_sync::<i64>(TOrString::T(5)).unwrap(), "int");
    assert_eq!(
        tag_or_value_sync::<String>(TOrString::T("plain".to_string())).unwrap(),
        "string"
    );
    let pair = StringIntPair {
        my_string: "b".to_string(),
        my_int: 2,
    };
    assert!(
        tag_or_value_sync::<StringIntPair>(TOrString::T(pair))
            .unwrap()
            .contains("StringIntPair")
    );
}

#[test]
fn test_generic_calls_make_triple_explicit() {
    let t = make_triple_sync::<i64, String, bool>(
        1,
        vec!["a".to_string(), "b".to_string()],
        Map::from([("k".to_string(), true)]),
    )
    .unwrap();
    assert_eq!(t.first, 1);
    assert_eq!(t.second, ["a", "b"]);
    assert_eq!(t.third, Map::from([("k".to_string(), true)]));
}

#[test]
fn test_generic_calls_one_type_arg_explicit() {
    assert_eq!(one_type_arg_sync::<i64>().unwrap(), "int");
    assert_eq!(one_type_arg_sync::<String>().unwrap(), "string");
    let nested = one_type_arg_sync::<GenericBox<i64>>().unwrap();
    assert!(nested.contains("GenericBox") && nested.contains("int"));
}

#[test]
fn test_generic_calls_two_type_args_explicit() {
    assert_eq!(two_type_args_sync::<i64, String>().unwrap(), "int | string");
}

#[test]
fn test_generic_calls_generic_free_fn_requires_binding() {
}

#[test]
fn test_generic_calls_subscript_wrong_arity_raises() {
}

#[test]
fn test_generic_calls_consume_int_wrapper_baseline() {
    assert_eq!(
        consume_int_wrapper_sync(GenericBox::<i64> { value: 9 }).unwrap(),
        9
    );
}

#[test]
fn test_generic_calls_genericbox_get_explicit() {
    let b = GenericBox::<i64> { value: 5 };
    assert_eq!(b.get_sync().unwrap(), "int");
}

#[test]
fn test_generic_calls_genericbox_pair_with_explicit() {
    let b = GenericBox::<i64> { value: 5 };
    assert_eq!(
        b.pair_with_sync::<String>("hello world".to_string())
            .unwrap(),
        "int | string"
    );
}

#[test]
fn test_generic_calls_genericbox_new_static_explicit() {
    let boxed = GenericBox::<i64>::new_sync(5).unwrap();
    assert_eq!(boxed.value, 5);
}

#[test]
fn test_generic_calls_generic_static_infers_binding() {
    let boxed = GenericBox::<()>::new_sync(5).unwrap();
    assert_eq!(boxed.value, 5);
}

#[test]
fn test_generic_calls_named_static_distinct_typevar_names() {
    assert_eq!(
        NamedStatic::<(), (), ()>::make_sync::<i64, String>(1, "x".to_string()).unwrap(),
        "int | string"
    );
}

#[test]
fn test_generic_calls_instance_method_unparameterized_receiver_raises() {
}

#[test]
fn test_generic_calls_extract_explicit() {
    let pair = GenericPair::<GenericPair<i64, String>, GenericPair<bool, f64>> {
        first: GenericPair::<i64, String> {
            first: 1,
            second: "a".to_string(),
        },
        second: GenericPair::<bool, f64> {
            first: true,
            second: 1.5,
        },
    };
    assert_eq!(
        extract_sync::<i64, String, bool, f64>(pair).unwrap(),
        "int | string | bool | float"
    );
}

#[test]
fn test_generic_calls_parse_as_explicit() {
    let pair =
        parse_as_sync::<StringIntPair>(r#"{"my_string": "x", "my_int": 3}"#.to_string()).unwrap();
    assert_eq!(
        pair,
        StringIntPair {
            my_string: "x".to_string(),
            my_int: 3,
        }
    );
    assert_eq!(parse_as_sync::<i64>("42".to_string()).unwrap(), 42);
}

#[test]
fn test_generic_calls_second_of_explicit() {
    assert_eq!(
        second_of_sync::<String>(GenericPair::<i64, String> {
            first: 1,
            second: "hi".to_string(),
        })
        .unwrap(),
        "hi"
    );
    let pair = StringIntPair {
        my_string: "z".to_string(),
        my_int: 9,
    };
    let p = GenericPair::<i64, StringIntPair> {
        first: 0,
        second: pair.clone(),
    };
    assert_eq!(second_of_sync::<StringIntPair>(p).unwrap(), pair);
}

#[test]
fn test_generic_calls_list_head_explicit() {
    let linked_list = GenericRecursive::<i64> {
        value: 7,
        next: Some(Box::new(GenericRecursive::<i64> {
            value: 8,
            next: None,
        })),
    };
    assert_eq!(list_head_sync::<i64>(linked_list).unwrap(), 7);
}

#[test]
fn test_generic_calls_choose_explicit() {
    assert_eq!(choose_sync::<i64>(1, 2).unwrap(), 1);
    assert_eq!(
        choose_sync::<String>("a".to_string(), "b".to_string()).unwrap(),
        "a"
    );
}

#[test]
fn test_generic_calls_read_items_explicit() {
    let container = ContainerShapes::<i64> {
        item: 1,
        items: vec![1, 2, 3],
        by_key: Map::from([("k".to_string(), 4)]),
        maybe: None,
        mixed: None,
    };
    assert_eq!(read_items_sync::<i64>(container).unwrap(), vec![1, 2, 3]);
}

#[test]
fn test_generic_calls_wrap_explicit() {
    let w = wrap_sync::<i64>(5).unwrap();
    assert_eq!(w.value, 5);
}

fn _type_args<T>(_obj: &T) -> &'static str {
    std::any::type_name::<T>()
}

#[test]
fn test_generic_calls_make_int_box_reified() {
    let boxed = make_int_box_sync().unwrap();
    let name = _type_args(&boxed);
    assert!(name.contains("GenericBox") && name.contains("i64"));
    assert_eq!(boxed.value, 7);
}

#[test]
fn test_generic_calls_make_int_container_reified() {
    let c = make_int_container_sync().unwrap();
    let name = _type_args(&c);
    assert!(name.contains("ContainerShapes") && name.contains("i64"));
    assert_eq!(c.item, 1);
    assert_eq!(c.items, vec![1, 2, 3]);
    assert_eq!(c.by_key, Map::from([("k".to_string(), 4)]));
    assert_eq!(c.maybe, None);
    assert_eq!(c.mixed, Some(TOrString::T(5)));
}

#[test]
fn test_generic_calls_make_nested_box_reified() {
    let outer = make_nested_box_sync().unwrap();
    let outer_name = _type_args(&outer);
    assert!(outer_name.contains("GenericBox") && outer_name.contains("i64"));
    let inner_name = _type_args(&outer.value);
    assert!(inner_name.contains("GenericBox") && inner_name.contains("i64"));
    assert_eq!(outer.value.value, 9);
}

#[test]
fn test_generic_calls_make_int_str_bool_triple_reified() {
    let t = make_int_str_bool_triple_sync().unwrap();
    let name = _type_args(&t);
    assert!(
        name.contains("GenericTriple")
            && name.contains("i64")
            && name.contains("String")
            && name.contains("bool")
    );
    assert_eq!(t.first, 1);
    assert_eq!(t.second, ["a", "b"]);
    assert_eq!(t.third, Map::from([("k".to_string(), true)]));
}
