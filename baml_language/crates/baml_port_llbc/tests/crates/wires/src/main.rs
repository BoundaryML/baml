//! Plain data that holds std types with no class in BAML: each crosses the
//! boundary as the number it is, and the struct that holds it by value.

use vault::{Host, Ledger, Limits, Span};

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

fn widened(span: Span) -> Span {
    Span {
        lines: span.lines.start..span.lines.end + 1,
        columns: *span.columns.start()..=*span.columns.end() / 2,
        offsets: span.offsets,
    }
}

fn total(span: &Span) -> usize {
    let mut sum = 0;
    for line in span.lines.clone() {
        sum += line;
    }
    for column in span.columns.clone() {
        sum += column as usize;
    }
    sum + span.offsets.as_ref().map_or(0, |o| o.contains(&0) as usize)
}

/// The ledger with one more of `word`, and what it held of size nine.
fn noted(mut ledger: Ledger, word: &str) -> (Ledger, Option<String>) {
    *ledger.counts.entry(word.to_owned()).or_insert(0) += 1;
    ledger.seen.insert(9);
    ledger.tags.insert(word.to_owned());
    let old = ledger.names.insert(9, word.to_owned());
    (ledger, old)
}

fn main() {
    for text in ["", "one two two", "a bb ccc bb a zzzzzzzzz"] {
        let ledger = vault::ledger(text);
        println!("{} of {}", vault::summed(&ledger), ledger.counts.len());
        let (ledger, old) = noted(ledger, "two");
        println!("{} after {old:?}", vault::summed(&ledger));
    }
    for text in ["", "ab", "abc", &"wide".repeat(80)] {
        let span = vault::span(text);
        println!("{} sums to {}", vault::measured(&span), total(&span));
        let wide = widened(span);
        println!("{} sums to {}", vault::measured(&wide), total(&wide));
        let empty = vault::drained(wide);
        println!("{} sums to {}", vault::measured(&empty), total(&empty));
    }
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
