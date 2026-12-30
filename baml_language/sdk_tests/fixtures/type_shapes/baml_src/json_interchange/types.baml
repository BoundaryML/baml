// JSON interchange: a host SDK's own JSON for these types must match BAML's
// (`baml.json.stringify`) and read back what `baml.json.decode` reads.
// The Rust SDK checks its optional `serde` impls against `to_json` and
// `from_json`.

enum Shade {
    Light,
    Dark,
}

class Label {
    text: string,
    note: string?,
}

class JsonDoc {
    title: string,
    count: int,
    ratio: float,
    done: bool,
    shade: Shade,
    subtitle: string?,
    tags: string[],
    scores: map<string, int>,
    label: Label,
    labels: Label[],
    amount: int | float,
    pick: int | Label,
    speed: "fast" | "slow",
    max_speed: ("fast" | "slow")?,
    // Rust keywords: `type` becomes `r#type`, `crate` becomes `crate_`.
    type: string,
    crate: int,
}

// `json` fields hold untyped JSON (`serde_json::Value` in Rust).
class JsonFields {
    payload: json,
    extra: json?,
    items: json[],
}

function to_json<T>(value: T) -> string throws baml.json.SerializationError {
    baml.json.stringify(value)
}

function from_json<T>(source: string) -> T throws baml.json.ParseError | baml.json.DecodeError {
    baml.json.decode<T>(source)
}

// `@json` attributes shape a class's JSON the same in `baml.json` and serde.
// The union is open: an object no member's tag matches is `WireOther`, and a
// member whose tag matches but whose fields do not is an error.
class WireDefault {
    type: "use-default",
}

@baml.json.OmitNulls
class WireVpc {
    type: "byo-vpc",
    @baml.json.Rename(key = "vpc-id")
    vpc_id_field: string,
    @baml.json.Rename(key = "subnet_ids")
    subnets: string[]?,
}

class WireOther {
    type: "UNKNOWN",
    @baml.json.Fallback
    raw: map<string, json>,
}

// A tag whose kind differs between a member and the fallback.
class WireStringCode {
    code: "two",
}

class WireNumberOther {
    code: 0,
    @baml.json.Fallback
    raw: map<string, json>,
}

class WireCoded {
    value: WireStringCode | WireNumberOther,
}

enum WireMode {
    @baml.json.Rename(key = "fast-mode")
    Fast
    Slow
}

@baml.json.OmitNulls
class WireSettings {
    network: (WireDefault | WireVpc | WireOther)?,
    mode: WireMode,
    name: string?,
}

// A union member reached through an alias keeps its tag.
type WireDefaultAlias = WireDefault

class WireAliased {
    network: WireDefaultAlias | WireOther,
}

// An optional literal under `@baml.json.OmitNulls`.
@baml.json.OmitNulls
class WireOptionalTag {
    mode: "forward"?,
    name: string,
}

@baml.json.OmitNulls
class WireConfig {
    id: string,
    kind: string?,
    @baml.json.Flatten
    extra: map<string, json>,
}
