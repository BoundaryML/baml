// A `?.` assignment stores only when the chain reaches its place, so the
// value checks against the place's own type. The `null` the chain's READ type
// adds for a skipped link is not a value the place admits; a place that is
// itself nullable still takes null.
interface OaNamed {
    name: string
    nick: string?
}

class OaDog {
    name: string
    nick: string?
    xs: int[]
    ys: (int?)[]
    counts: map<string, int>
    friend: OaDog?
    implements OaNamed {}
}

type OaMaybe = string?

class OaAliased {
    label: OaMaybe
}

function oa_class_field(x: OaDog?, s: string, maybe: string?) -> void throws never {
    let read = x?.name;
     // ^^^^ string | null
    x?.name = s;
    x?.name = null;
           // ^^^^ mismatch: expected string, got null
    x?.name = maybe;
           // ^^^^^ mismatch: expected string, got string | null
}

function oa_interface_field(x: OaNamed?, s: string, maybe: string?) -> void throws never {
    x?.name = s;
    x?.name = null;
           // ^^^^ mismatch: expected string, got null
    x?.name = maybe;
           // ^^^^^ mismatch: expected string, got string | null
    x?.nick = null;
    x?.nick = maybe;
}

function oa_deep_field(x: OaDog?) -> void throws never {
    x?.friend?.name = null;
                   // ^^^^ mismatch: expected string, got null
    x?.friend?.nick = null;
    x?.friend = null;
}

function oa_index(x: OaDog?, xs: int[]?, ys: (int?)[]?) -> void {
    x?.xs[0] = 1;
    x?.xs[0] = null;
            // ^^^^ mismatch: expected int, got null
    x?.counts["a"] = null;
                  // ^^^^ mismatch: expected int, got null
    xs?.[0] = 1;
    xs?.[0] = null;
           // ^^^^ mismatch: expected int, got null
    x?.ys[0] = null;
    ys?.[0] = null;
}

function oa_nullable_field(x: OaDog?, a: OaAliased?, maybe: string?) -> void throws never {
    x?.nick = null;
    x?.nick = maybe;
    a?.label = null;
}

function oa_generic<T>(xs: T[]?, value: T) -> void {
    xs?.[0] = value;
    xs?.[0] = null;
           // ^^^^ mismatch: expected T, got null
}
