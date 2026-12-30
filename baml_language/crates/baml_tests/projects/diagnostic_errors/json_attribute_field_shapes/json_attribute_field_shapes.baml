// `@baml.json.Flatten` and `@baml.json.Fallback` fields: what the field and its class
// must look like. Each class is an independent case.

// A fallback class needs a literal field to name the union's tag.
class FallbackWithoutTag { @baml.json.Fallback raw: map<string, json> }

// A field JSON has to read cannot be `@sap.Skip`ped: the flattened field ...
class SkippedFlatten { @baml.json.Flatten @sap.Skip x: map<string, json> }
// ... or a fallback class's tag (which also leaves it with no tag, the second
// expected diagnostic).
class SkippedFallbackTag { @sap.Skip type: "x", @baml.json.Fallback raw: map<string, json> }

// One field cannot be both flatten and fallback.
class FlattenAndFallbackOnOneField { type: "x", @baml.json.Flatten @baml.json.Fallback raw: map<string, json> }

// Flatten and fallback need a `map<string, json>` field.
class FlattenOnString { @baml.json.Flatten x: string }
class FallbackOnMapOfInt { type: "x", @baml.json.Fallback x: map<string, int> }

// A field that holds the object's keys has no key to rename.
class RenamedFlatten { @baml.json.Flatten @baml.json.Rename(key = "y") x: map<string, json> }

// A class has one field for the rest of the object.
class TwoFlattens { @baml.json.Flatten x: map<string, json>, @baml.json.Flatten y: map<string, json> }
class FlattenAndFallback { type: "x", @baml.json.Flatten x: map<string, json>, @baml.json.Fallback y: map<string, json> }

// A fallback class holds only literals beside the object.
class FallbackWithNonLiteral { type: "x", name: string, @baml.json.Fallback raw: map<string, json> }

// Each attribute stays where it has meaning: `@baml.json.OmitNulls` is a class
// attribute, and `@baml.json.Flatten` is not one.
class OmitNullsOnField { @baml.json.OmitNulls a: string? }
@baml.json.Flatten
class FlattenOnClass { a: map<string, json> }
