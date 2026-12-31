// A missing case names types the way the source does
class Entry {
    value: unknown
    done: bool
}

function missing_types(e: Entry) -> int {
    match (e) {
        own Entry { value: i: int, done: true } => 1,
        own Entry { value: m: map<string, int>, done: true } => 2,
        own Entry { value: l: string[], done: true } => 3,
        Entry { value: _, done: true } => 4,
    }
}
