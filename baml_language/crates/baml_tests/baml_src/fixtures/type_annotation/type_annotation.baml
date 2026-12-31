function test_type_annotation() -> string {
    own t: reflect.Type = reflect.Type.of<string>();
    return "ok";
}
