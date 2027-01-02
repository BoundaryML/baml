function tag_or_value<T>(own x: T | string | null) -> T? {
    match (own x) {
        own s: string => null,
        null => null,
        own v: T => v,
    }
}

function typevar_first<T>(own x: T | string | null) -> T? {
    match (own x) {
        own v: T => v,
        own s: string => null,
        null => null,
    }
}

class Sentinel {
}

function typevar_with_class_sibling<T>(own x: T | Sentinel) -> T? {
    own y: T | Sentinel = x;
    match (own y) {
        Sentinel {} => null,
        own v: T => v,
    }
}

test "tag-or-value union TypeVar match compiles" {
    assert.equal(tag_or_value<int>(7), 7)
}

test "TypeVar arm first leaves concrete arms reachable" {
    assert.equal(typevar_first<int>("hello"), null)
}

test "TypeVar union with a class sibling compiles" {
    assert.equal(typevar_with_class_sibling<int>(9), 9)
}
