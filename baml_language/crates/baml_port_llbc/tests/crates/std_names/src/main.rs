//! A dependency with the name of a crate that the standard library is built
//! from: the constants are those of the dependency.

fn sharing(shared: bool) -> i32 {
    if shared {
        libc::MAP_SHARED
    } else {
        libc::MAP_PRIVATE
    }
}

fn main() {
    println!("{} {}", sharing(true), sharing(false));
}
