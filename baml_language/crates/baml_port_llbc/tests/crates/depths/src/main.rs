//! Depends on `far` through `near`, and on `shared` both directly and through
//! `far`.

fn main() {
    println!("{} {}", near::area(3), shared::twice(4));
}
