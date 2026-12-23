/// A crate-qualified rust function.
//rust:async
rust    "http"    function   get(url: string) -> string   throws never

rust "my_crate_2"   class   Response {
    rust function status(self) -> int
    //rust:allow_object_writes
    rust   "other"   function helper(a: int, really_long_parameter_name: string, another_long_parameter: float) -> int throws never
}
