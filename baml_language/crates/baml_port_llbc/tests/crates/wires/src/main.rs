//! Plain data that holds std types with no class in BAML: each crosses the
//! boundary as the number it is, and the struct that holds it by value.

use vault::{Host, Limits};

fn describe(limits: &Limits) -> String {
    let retries = match limits.retries {
        Some(n) => n.get() as usize,
        None => 0,
    };
    format!("{}: {} workers, {retries} retries", limits.name, limits.workers.get() + retries)
}

fn moved(host: Host, port: u16) -> Host {
    Host { port, ..host }
}

fn main() {
    for text in ["4,2", "9", "none"] {
        let limits = vault::limits(text);
        println!("{}", describe(&limits));
        println!("{}", describe(&vault::doubled(limits)));
    }
    for text in ["10.1.2.3", "::1", "2001:db8::ff00:42:8329", "nowhere"] {
        let host = vault::host(text);
        println!("{}", vault::shown(&host));
        println!("{}", vault::shown(&moved(host, 80)));
    }
}
