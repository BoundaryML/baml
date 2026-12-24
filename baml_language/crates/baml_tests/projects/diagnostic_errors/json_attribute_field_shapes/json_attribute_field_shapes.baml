// `@baml.json.Flatten` and `@baml.json.Fallback` fields: what the field and its class
// must look like. Each class is an independent case.

// A fallback class needs a literal field to name the union's tag.
class FallbackWithoutTag { raw: map<string, json> @baml.json.Fallback }

// A field JSON has to read cannot be `@sap.Skip`ped: the flattened field ...
class SkippedFlatten { x: map<string, json> @baml.json.Flatten @sap.Skip }
// ... or a fallback class's tag (which also leaves it with no tag, the second
// expected diagnostic).
class SkippedFallbackTag { type: "x" @sap.Skip, raw: map<string, json> @baml.json.Fallback }

// One field cannot be both flatten and fallback.
class FlattenAndFallbackOnOneField { type: "x", raw: map<string, json> @baml.json.Flatten @baml.json.Fallback }

// Flatten and fallback need a `map<string, json>` field.
class FlattenOnString { x: string @baml.json.Flatten }
class FallbackOnMapOfInt { type: "x", x: map<string, int> @baml.json.Fallback }

// A field that holds the object's keys has no key to rename.
class RenamedFlatten { x: map<string, json> @baml.json.Flatten @baml.json.Rename(key = "y") }

// A class has one field for the rest of the object.
class TwoFlattens { x: map<string, json> @baml.json.Flatten, y: map<string, json> @baml.json.Flatten }
class FlattenAndFallback { type: "x", x: map<string, json> @baml.json.Flatten, y: map<string, json> @baml.json.Fallback }

// A fallback class holds only literals beside the object.
class FallbackWithNonLiteral { type: "x", name: string, raw: map<string, json> @baml.json.Fallback }

// Each attribute stays where it has meaning: `@baml.json.OmitNulls` is a class
// attribute, and `@@baml.json.Flatten` is not one.
class OmitNullsOnField { a: string? @baml.json.OmitNulls }
class FlattenOnClass { a: map<string, json> @@baml.json.Flatten }
