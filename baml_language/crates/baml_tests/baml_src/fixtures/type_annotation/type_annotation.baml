function test_type_annotation() -> string {
    let t: reflect.Type = reflect.Type.of<string>();
    return "ok";
}
