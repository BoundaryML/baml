function u(r: int | string, x: int) -> int {
    own q: VeryLongTypeNameNumberOne | VeryLongTypeNameNumberTwo | VeryLongTypeNameNumberThree = 1;
    match (x) {
        own y:
        // own
        int => 1,
        [aaaaaaaaaaaaaaaaaaaaaaaaaaaa, bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb, cccccccccccccccccccccccccccc, d] => 4,
        _ => 0,
    }
}
