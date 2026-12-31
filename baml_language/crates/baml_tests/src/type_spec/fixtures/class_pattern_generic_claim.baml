// Class patterns claim their union member by INSTANTIATION
//
// Against `Box<int> | Box<string>`, the pattern `Box<int> { .. }`
// claims exactly the `Box<int>` member (same class AND agreeing args),
// so per-instantiation arms compose to exhaustive coverage - the same
// member attribution bare type patterns already get.
class PgBox<T> {
    value: T
}

function pg_field(box: PgBox<int> | PgBox<string>) -> int throws never {
    own n = match (box) {
     // ^ int
        own PgBox<int> { value: v: int } => v,
        own PgBox<string> { value: s: string } => s.length(),
    };
    n
}

function pg_unit(box: PgBox<int> | PgBox<string>) -> int throws never {
    match (box) {
        PgBox<int> {} | PgBox<string> {} => 7
    }
}
