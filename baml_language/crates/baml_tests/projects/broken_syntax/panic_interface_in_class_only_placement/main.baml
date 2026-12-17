// `//baml:in_class_only` can only be attached to an interface definition: on a
// class, a function or an enum it is an error.

//baml:in_class_only
class A { x: int }

//baml:in_class_only
function f() -> int { 1 }

//baml:in_class_only
enum E { A }
