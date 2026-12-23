/// A gcd.
//rust:allow_object_writes
rust   function gcd(a: int, b: int) -> int   throws never

builtin    function   type_of<T>() -> reflect.Type

rust class Counter {
    //rust:async
    rust function   new(start: int) -> Counter
    //rust:allow_object_writes
    //rust:async
    rust function add(self, n: int, really_long_parameter_name: string, another_long_parameter: float) -> int throws never
}
