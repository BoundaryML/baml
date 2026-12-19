use baml_sdk::void::no_op_sync;

#[test]
fn test_void_no_op() {
    no_op_sync().unwrap();
}
