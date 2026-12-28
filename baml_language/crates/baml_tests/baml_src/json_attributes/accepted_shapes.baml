// `@json` attribute shapes that compile: each declaration below is checked
// only by compiling cleanly.

// Members that read no object (`string`, `null`) may sit beside a fallback,
// whether in an alias, an optional, or a list.
class AcceptedKnown { type: "known", name: string }
class AcceptedOther { type: "UNKNOWN", raw: map<string, json> @baml.json.Fallback }
type AcceptedThing = AcceptedKnown | AcceptedOther | string | null
class AcceptedHolder {
    value: (AcceptedKnown | AcceptedOther)?,
    items: (string | AcceptedKnown | AcceptedOther)[],
}

// `map<string, json>` is recognized through aliases.
type AliasedJson = json
type AliasedKey = string
class FlattenThroughAliases { extra: map<AliasedKey, AliasedJson> @baml.json.Flatten }

// A method named `to_json` from an unrelated interface is not a `baml.ToJson`
// override, so the class's attributes still apply.
interface NamedToJson { function to_json(self) -> string throws never; }
class UnrelatedToJson { a: string @baml.json.Rename(key = "b") }
implements NamedToJson for UnrelatedToJson {
    function to_json(self) -> string throws never { "x" }
}

// Implementing `baml.ToJson` without overriding `to_json` keeps the default,
// so the class's attributes still apply.
class DefaultToJson { a: string @baml.json.Rename(key = "b"), implements baml.ToJson { } }

// A fallback field holds the object's keys, so it shares no key with a field
// renamed to its name.
class FallbackSharesNoKey {
    raw: map<string, json> @baml.json.Fallback,
    other: "x" @baml.json.Rename(key = "raw"),
}
