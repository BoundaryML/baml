// A missing case names types the way the source does
class Entry {
    value: unknown
    done: bool
}

function missing_types(e: Entry) -> int {
    match (e) {
        Entry { value: let i: int, done: true } => 1,
        Entry { value: let m: map<string, int>, done: true } => 2,
        Entry { value: let l: string[], done: true } => 3,
        Entry { value: _, done: true } => 4,
    }
}
