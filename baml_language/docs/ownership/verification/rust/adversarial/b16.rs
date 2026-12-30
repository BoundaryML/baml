include!("../prelude.rs");
// what: spawn |mut w.cars| {...}; spawn { print(w.people); }: is an unlisted use the field or the whole object?
// doc: accept
// rust: ok
// kind: agree (was unclear, fixed)
struct World { cars: Vec<i32>, people: Vec<i32> }
fn f(mut w: World) { std::thread::scope(|s| { s.spawn(|| w.cars.push(1)); s.spawn(|| print(&w.people)); }); }
