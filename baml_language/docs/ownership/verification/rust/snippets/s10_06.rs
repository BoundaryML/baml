include!("../prelude.rs");
// doc: aebbd711 scope {
fn f(mut stage: i32, mut fuel: Vec<i32>) {
    std::thread::scope(|s| {
        while stage > 0 {
            s.spawn(|| { fuel.push(1); }); //~ ERR E0499
            stage -= 1;
        }
    });
}
