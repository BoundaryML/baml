//! Values of types that dereference to what they wrap. One whose fields can
//! be made public crosses to BAML whole. One whose field could then be taken
//! for a field of what it wraps is left as it was written.

use wraps::{Holder, Outer, Pair, Text, Window};

struct Settings {
    name: Text,
    limit: u32,
}

fn settings(name: &str, limit: u32) -> Settings {
    Settings {
        name: Text::new(name),
        limit,
    }
}

fn describe(settings: &Settings) -> String {
    format!("{} bytes, limit {}", settings.name.len(), settings.limit)
}

fn main() {
    let settings = settings("needle", 3);
    println!("{} {}", describe(&settings), wraps::initial(&settings.name));
    let outer = Outer::new(Pair(4, 5), 6);
    println!("{} {}", wraps::first(&outer), wraps::total(&outer));
    println!("{}", wraps::held(&Holder::new(Pair(7, 8))));
    println!("{}", wraps::begin(&Window::new(9, 20)));
}
