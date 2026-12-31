function f(t: (int, string)) -> int {
    own ( a , b , ) = t;
    own ( c , ) = (1,);
    match (t) {
        ( 0 , _ ) => 0,
        _ => 2,
    }
}
