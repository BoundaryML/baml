// `@json.flatten` and `@json.fallback` fields: what the field and its class
// must look like. Each class is an independent case.

// A fallback class needs a literal field to name the union's tag.
class FallbackWithoutTag { raw: map<string, json> @json.fallback }

// A field JSON has to read cannot be `@skip`ped: the flattened field ...
class SkippedFlatten { x: map<string, json> @json.flatten @skip }
// ... or a fallback class's tag (which also leaves it with no tag, the second
// expected diagnostic).
class SkippedFallbackTag { type: "x" @skip, raw: map<string, json> @json.fallback }

// One field cannot be both flatten and fallback.
class FlattenAndFallbackOnOneField { type: "x", raw: map<string, json> @json.flatten @json.fallback }

// Flatten and fallback need a `map<string, json>` field.
class FlattenOnString { x: string @json.flatten }
class FallbackOnMapOfInt { type: "x", x: map<string, int> @json.fallback }

// A field that holds the object's keys has no key to rename.
class RenamedFlatten { x: map<string, json> @json.flatten @json.rename("y") }

// A class has one field for the rest of the object.
class TwoFlattens { x: map<string, json> @json.flatten, y: map<string, json> @json.flatten }
class FlattenAndFallback { type: "x", x: map<string, json> @json.flatten, y: map<string, json> @json.fallback }

// A fallback class holds only literals beside the object.
class FallbackWithNonLiteral { type: "x", name: string, raw: map<string, json> @json.fallback }

// Each attribute stays where it has meaning: `@json.omit_nulls` is a class
// attribute, and `@@json.flatten` is not one.
class OmitNullsOnField { a: string? @json.omit_nulls }
class FlattenOnClass { a: map<string, json> @@json.flatten }
