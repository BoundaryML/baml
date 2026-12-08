class WireOther {
    type: "UNKNOWN",
    raw: map<string, json> @json.fallback,
}

class WireConfig {
    id: string,
    kind: string?,
    extra: map<string, json> @json.flatten,

    @@json.omit_nulls
}

function main_test() -> string throws never {
    let c = baml.json.decode<WireConfig>("{\"id\":\"a\",\"x\":1,\"y\":\"z\"}") catch (e) { _ => null };
    let rc = if (c == null) { "flatten: decode failed" } else { "flatten: extra has " + c.extra.length().to_string() + " keys" };
    let o = baml.json.decode<WireOther>("{\"type\":\"SOMETHING\",\"q\":1}") catch (e) { _ => null };
    let ro = if (o == null) { "fallback: decode failed" } else { "fallback: raw has " + o.raw.length().to_string() + " keys" };
    rc + " | " + ro
}
