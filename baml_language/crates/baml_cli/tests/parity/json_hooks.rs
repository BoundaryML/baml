//! Results whose classes write their own JSON or flatten a map into it. A
//! program like this always gets the full codec, so both wasm builds run the same code.

use crate::{Program, json, prints, throws};

pub(crate) const PROGRAM: Program = Program {
    source: r#"
@baml.json.OmitNulls
class FlatOmit { k: int?, @baml.json.Flatten rest: map<string, baml.json.json> }
function flat_omit() -> FlatOmit { FlatOmit { k: null, rest: { "k": 2 } } }
class Flat { id: int, @baml.json.Flatten rest: map<string, baml.json.json>, other: int? }
function flat(key: string) -> Flat { let rest: map<string, baml.json.json> = {}; rest[key] = 2; Flat { id: 1, rest: rest, other: null } }
class Id {
    v: int
    implements baml.ToJson {
        function to_json(self) -> baml.json.json { `id-${self.v}` }
    }
}
class Holder { id: Id, n: int }
class Money {
    cents: int
    implements baml.ToString { function to_string(self) -> string { `$${self.cents}` } }
}
class Changer {
    owner: Owner
    implements baml.ToJson {
        function to_json(self) -> baml.json.json { self.owner.after = "changed"; self.owner.list.push(9); "hook" }
    }
}
class Owner { c: Changer?, after: string, list: int[] }
class Refuser {
    n: int
    implements baml.ToJson {
        function to_json(self) -> baml.json.json throws baml.json.SerializationError {
            throw baml.json.SerializationError { message: "no", path: "", reason: "custom" }
        }
    }
}

function changed() -> Owner {
    let o = Owner { c: null, after: "before", list: [1] };
    o.c = Changer { owner: o };
    o
}
function refused() -> map<string, unknown[]> { { "a": [1, Refuser { n: 1 }] } }
function thrown() -> null { throw { "k": [Money { cents: 1 }, Money { cents: 2 }], "j": (Money { cents: 3 },) } }
function grows() -> string {
    let v: unknown = [Id { v: 1 }, Money { cents: 1 }, [{ "a": [{ "b": 1 }] }]];
    let i = 0;
    while (i < 6) { v = [v]; i += 1; }
    `${baml.json.stringify(v)} ${string.from(v)}`
}
class Swap {
    owner: Swapped?
    implements baml.ToJson {
        function to_json(self) -> baml.json.json {
            let huge: unknown = 0;
            for (let i = 0; i < 30; i += 1) { huge = [huge, huge]; }
            match (self.owner) { null => null, let o: Swapped => { o.list = huge; } };
            "s"
        }
    }
}
class Swapped { first: Swap, list: unknown }
function swapped_for_huge() -> int {
    let s = Swapped { first: Swap { owner: null }, list: baml.Array.filled(1100000, 0) };
    s.first.owner = s;
    baml.json.stringify(s).length()
}
function one() -> Id { Id { v: 1 } }
function two() -> Id[] { [Id { v: 1 }, Id { v: 2 }] }
function nested() -> Holder { Holder { id: Id { v: 3 }, n: 4 } }

class Shown { v: int implements baml.ToString { function to_string(self) -> string { `shown-${self.v}` } } }
function dates() -> baml.time.PlainDate[] { [baml.time.PlainDate.parse("2024-02-29"), baml.time.PlainDate.parse("2024-03-01")] }
function throw_one() -> int { throw [Shown { v: 1 }] }
function throw_two() -> int { throw [Shown { v: 1 }, Shown { v: 2 }] }
"#,
    rows: &[
        json!("flat", r#"{"key":"x"}"#, prints(r#"{"id":1,"x":2,"other":null}"#)),
        // A declared field wins over a flattened map, on either side of it.
        json!("flat", r#"{"key":"id"}"#, prints(r#"{"id":1,"other":null}"#)),
        json!("flat", r#"{"key":"other"}"#, prints(r#"{"id":1,"other":null}"#)),
        // Unless the field is left out.
        json!("flat_omit", r#"{}"#, prints(r#"{"k":2}"#)),
        json!("one", "{}", prints(r#""id-1""#)),
        json!("two", "{}", prints(r#"["id-1","id-2"]"#)),
        json!("nested", "{}", prints(r#"{"id":"id-3","n":4}"#)),
        // A list is read when the walk reaches it, a class when it is entered.
        json!("changed", "{}", prints(r#"{"c":"hook","after":"before","list":[1,9]}"#)),
        // The size limit goes by the list being written, not by its replacement.
        json!("swapped_for_huge", "{}", prints("2200022")),
        json!("refused", "{}", throws(r#"path: "[\"a\"][1]", reason: "unserializable""#)),
        json!("thrown", "{}", throws(r#"{"k": [$1, $2], "j": ($3,)}"#)),
        // The walk outgrows its first store of values after a hook ran.
        json!(
            "grows",
            "{}",
            prints(r#"[[[[[[["id-1",{"cents":1},[{"a":[{"b":1}]}]]]]]]]] [[[[[[[Id { v: 1 }, $1, [{"a": [{"b": 1}]}]]]]]]]]"#)
        )
        .env(&[("BAML_GC_STRESS", "1")]),
        json!("dates", r#"{}"#, prints(r#"["2024-02-29","2024-03-01"]"#)),
        json!("throw_one", r#"{}"#, throws("shown-1")),
        json!("throw_two", r#"{}"#, throws("shown-2")),
    ],
};
