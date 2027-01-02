// Test `type` as a type annotation in various positions

// In a let binding
function test_let_binding() -> string {
    own t: reflect.Type = reflect.Type.of<string>();
    return "ok";
}

// As a function parameter type
function test_param(t: reflect.Type) -> string {
    return "ok";
}

// As a function return type
function test_return_type() -> reflect.Type {
    return reflect.Type.of<string>();
}

// Optional type
function test_optional(function_name: string) -> string {
    own t: reflect.Type? = null;
    return "ok";
}

// List of types
function test_list(function_name: string) -> string {
    own ts: reflect.Type[] = [];
    return "ok";
}

// Union with type
function test_union(function_name: string) -> string {
    own t: reflect.Type | string = "hello";
    return "ok";
}

// Map value
function test_map(function_name: string) -> string {
    own m: map<string, reflect.Type> = {};
    return "ok";
}
