function f(t: reflect.Type, value: int) -> int {
    type T=t
    type B   extends   Named&Tagged<int> = pkg.get_class("C").as_type();
    type E extends Named = t else {   return 0 }
    type C extends Named = t // keep this
    own annotated: Wrapper<T>? = null
    match (value) {
        Wrapper<T> => 1,
        _ => 0
    }
}
