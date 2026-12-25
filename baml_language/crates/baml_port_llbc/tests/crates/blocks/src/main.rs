//! Methods a macro of a crate kept in Rust writes in anonymous `const _`
//! blocks: each is called through its type.

use flags::{Access, Mode, Named};

fn describe(access: &Access) -> String {
    format!("{} ({})", access.name(), access.bits())
}

fn widened(access: &Access, by: u32) -> Access {
    access.with(&Access::from_bits(by))
}

fn quiet(bits: u32) -> bool {
    let mode: Mode = Named::of(bits);
    mode.contains(&Mode::from_bits(1))
}

fn main() {
    let read = Access::from_bits(1);
    println!("{}", describe(&read));
    let more = widened(&read, 6);
    println!("{}", describe(&more));
    println!("{} {}", more.contains(&read), read.contains(&more));
    println!("{}", describe(&Access::from_bits(8)));
    println!("{} {}", quiet(3), quiet(2));
    println!("{}", <Mode as Named>::of(7).name());
}
