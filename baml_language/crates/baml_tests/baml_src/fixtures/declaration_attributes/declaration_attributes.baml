// Attributes precede the declaration they annotate: a class, an enum, a class
// field or an enum variant. Any number of attributes may precede a field of
// any type shape, in any order.

class Fizz {
  x: int
}

class UA { x: int }
class UB { x: int }
class UC { x: int }

class AttributeOrdering {
  @sap.stream.Done
  stream_only: Fizz
  @sap.Alias(name = "alias_only_name")
  alias_only: Fizz
  @sap.stream.Done
  @sap.Alias(name = "stream_then_alias_name")
  stream_then_alias: Fizz
  @sap.Alias(name = "alias_then_stream_name")
  @sap.stream.Done
  alias_then_stream: Fizz
  @sap.Alias(name = "interleaved_name")
  @sap.stream.Done
  @sap.Description(text = "interleaved")
  interleaved: Fizz
  @sap.stream.Done
  @sap.stream.MustExist
  stream_pair: Fizz
  @sap.stream.Done
  @sap.Alias(name = "split_stream_pair_name")
  @sap.stream.MustExist
  split_stream_pair: Fizz
  @sap.Alias(name = "plain_pair_name")
  @sap.Description(text = "plain pair")
  plain_pair: Fizz
}

class AttributesAfterTypeShapes {
  @sap.stream.Done
  union_stream: UA | UB | UC
  @sap.Alias(name = "union_alias_name")
  union_alias: UA | UB | UC
  @sap.Alias(name = "union_mixed_name")
  @sap.stream.Done
  union_mixed: UA | UB | UC
  @sap.stream.Done
  parenthesized_union: (UA | UB)
  @sap.Alias(name = "parenthesized_union_mixed_name")
  @sap.stream.Done
  parenthesized_union_mixed: (UA | UB)
  @sap.Alias(name = "parenthesized_union_list_name")
  parenthesized_union_list: (UA | UB)[]
  @sap.stream.Done
  optional_class: Fizz?
  @sap.Alias(name = "class_list_name")
  @sap.stream.Done
  class_list: Fizz[]
  @sap.Alias(name = "optional_class_list_name")
  @sap.stream.Done
  optional_class_list: Fizz[]?
  @sap.Alias(name = "class_map_name")
  @sap.stream.Done
  class_map: map<string, Fizz>
}

@sap.Description(text = "Incident priority levels")
enum Priority {
  @sap.Alias(name = "critical")
  @sap.Description(text = "drop everything")
  Critical
  @sap.Alias(name = "high")
  High
  @sap.Description(text = "the default")
  Normal
  @sap.Skip
  Retired
}

@sap.Description(text = "T-shirt sizes")
@sap.Alias(name = "TShirtSize")
enum Size {
  Small
  Medium
  Large
}

@sap.stream.Done
class Point {
  x: float
  y: float
}

@sap.stream.Done
@sap.Description(text = "Configuration entry")
class ConfigEntry {
  key: string
  value: string
}

class References {
  @sap.Alias(name = "p")
  priority: Priority
  size: Size
  @sap.Alias(name = "pt")
  point: Point
  points: Point[]
  maybe_point: Point?
  entries: map<string, ConfigEntry>
}
