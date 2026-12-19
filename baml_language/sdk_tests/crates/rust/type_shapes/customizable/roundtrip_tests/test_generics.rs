use baml_sdk::generics::{
    Box, DifferingInstantiation, GenericBinaryTree, GenericLinkedList, NestedGenerics, Wrapper,
    round_trip_box_int_sync, round_trip_differing_instantiation_sync,
    round_trip_generic_binary_tree_int_sync, round_trip_generic_linked_list_int_sync,
    round_trip_nested_generics_sync, round_trip_wrapper_int_sync,
};

#[test]
fn test_generics_round_trip_wrapper_int() {
    let w = Wrapper::<i64> { value: 5 };
    assert_eq!(round_trip_wrapper_int_sync(w.clone()).unwrap(), w);
}

#[test]
fn test_generics_round_trip_generic_linked_list_int() {
    let ll = GenericLinkedList::<i64> {
        value: 1,
        next: Some(std::boxed::Box::new(GenericLinkedList::<i64> {
            value: 2,
            next: None,
        })),
    };
    assert_eq!(
        round_trip_generic_linked_list_int_sync(ll.clone()).unwrap(),
        ll
    );
}

#[test]
fn test_generics_round_trip_generic_binary_tree_int() {
    let t = GenericBinaryTree::<i64> {
        value: 1,
        left: None,
        right: None,
    };
    assert_eq!(
        round_trip_generic_binary_tree_int_sync(t.clone()).unwrap(),
        t
    );
}

#[test]
fn test_generics_round_trip_box_int() {
    let b = Box::<i64> {
        value: 3,
        wrapped: Wrapper::<i64> { value: 4 },
    };
    assert_eq!(round_trip_box_int_sync(b.clone()).unwrap(), b);
}

#[test]
fn test_generics_round_trip_nested_generics() {
    let n = NestedGenerics {
        ww: Wrapper::<Wrapper<i64>> {
            value: Wrapper::<i64> { value: 1 },
        },
        wl: Wrapper::<Vec<i64>> { value: vec![1, 2] },
        wr: Wrapper::<GenericLinkedList<i64>> {
            value: GenericLinkedList::<i64> {
                value: 9,
                next: None,
            },
        },
    };
    assert_eq!(round_trip_nested_generics_sync(n.clone()).unwrap(), n);
}

#[test]
fn test_generics_round_trip_differing_instantiation() {
    let d = DifferingInstantiation {
        list: GenericLinkedList::<Wrapper<i64>> {
            value: Wrapper::<i64> { value: 1 },
            next: None,
        },
    };
    assert_eq!(
        round_trip_differing_instantiation_sync(d.clone()).unwrap(),
        d
    );
}
