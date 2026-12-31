// Every member of a union beside a `@baml.json.Fallback` class must be told apart
// by a literal tag field. Each case below is its own declaration; `Known` and
// `Other` are the valid tagged member and fallback they share.

class Known { type: "known", name: string }
class Other { type: "UNKNOWN", @baml.json.Fallback raw: map<string, json> }

// A class with no literal field for the tag, in a type alias.
class PlainInAlias { name: string }
type ThingWithPlain = Known | PlainInAlias | Other

// The same, in a field's union.
class PlainInField { name: string }
class HolderWithPlain { value: PlainInField | Other }

// A map reads any object, so it has no tag.
type ThingWithMap = Known | map<string, json> | Other

// `unknown` has no tag.
class HolderWithUnknown { value: Known | unknown | Other }

// A type parameter has no tag.
class TypeParamBox<T> { value: T | Other }

// Every spelling of a union is checked: parameter, return, type argument,
// list inside an optional or a union, tuple, and map value inside an alias.
class PlainSpelled { name: string }
class SpellingBox<T> { v: T }
function UnionInParameter(p: Known | Other | PlainSpelled) -> int { 1 }
function UnionInReturn() -> Known | Other | PlainSpelled { throw 1 }
class UnionInTypeArgument { b: SpellingBox<Other | PlainSpelled> }
class UnionInOptionalList { b: (Other | PlainSpelled)[]? }
class UnionInListBesideString { b: (Other | PlainSpelled)[] | string }
class UnionInTuple { b: (Other | PlainSpelled, int) }
type UnionInMapValue = map<string, (Other | PlainSpelled)[]> | null

// Two members whose only literal field holds the same value cannot be told apart.
class SameTagA { type: "x", a: int }
class SameTagB { type: "x", b: int }
class SameTagFallback { type: "UNKNOWN", @baml.json.Fallback raw: map<string, json> }
type SameTag = SameTagA | SameTagB | SameTagFallback

// `@alias` renames the tag only under aliased names, so in JSON the member has
// no field that matches the fallback's tag key.
class AliasedTag { @sap.Alias(name = "kind") type: "a" }
class AliasedTagFallback { type: "UNKNOWN", @baml.json.Fallback raw: map<string, json> }
type AliasedTagUnion = AliasedTag | AliasedTagFallback

// A second fallback class is a member with no matching tag.
class AnotherFallback { kind: "x", @baml.json.Fallback raw: map<string, json> }
type TwoFallbacks = Other | AnotherFallback
