// Attributes trail the declaration they annotate: a class field, an enum
// variant, or (with `@@`) the class or enum itself. Any number of attributes
// may follow a field of any type shape, in any order.

class Fizz {
  x int
}

class UA { x int }
class UB { x int }
class UC { x int }

class AttributeOrdering {
  stream_only Fizz @sap.stream.Done
  alias_only Fizz @sap.Alias("alias_only_name")
  stream_then_alias Fizz @sap.stream.Done @sap.Alias("stream_then_alias_name")
  alias_then_stream Fizz @sap.Alias("alias_then_stream_name") @sap.stream.Done
  interleaved Fizz @sap.Alias("interleaved_name") @sap.stream.Done @sap.Description("interleaved")
  stream_pair Fizz @sap.stream.Done @sap.stream.MustExist
  split_stream_pair Fizz @sap.stream.Done @sap.Alias("split_stream_pair_name") @sap.stream.MustExist
  plain_pair Fizz @sap.Alias("plain_pair_name") @sap.Description("plain pair")
}

class AttributesAfterTypeShapes {
  union_stream UA | UB | UC @sap.stream.Done
  union_alias UA | UB | UC @sap.Alias("union_alias_name")
  union_mixed UA | UB | UC @sap.Alias("union_mixed_name") @sap.stream.Done
  parenthesized_union (UA | UB) @sap.stream.Done
  parenthesized_union_mixed (UA | UB) @sap.Alias("parenthesized_union_mixed_name") @sap.stream.Done
  parenthesized_union_list (UA | UB)[] @sap.Alias("parenthesized_union_list_name")
  optional_class Fizz? @sap.stream.Done
  class_list Fizz[] @sap.Alias("class_list_name") @sap.stream.Done
  optional_class_list Fizz[]? @sap.Alias("optional_class_list_name") @sap.stream.Done
  class_map map<string, Fizz> @sap.Alias("class_map_name") @sap.stream.Done
}

enum Priority {
  Critical @sap.Alias("critical") @sap.Description("drop everything")
  High @sap.Alias("high")
  Normal @sap.Description("the default")
  Retired @sap.Skip
  @@sap.Description("Incident priority levels")
}

enum Size {
  Small
  Medium
  Large
  @@sap.Description("T-shirt sizes")
  @@sap.Alias("TShirtSize")
}

class Point {
  x float
  y float
  @@sap.stream.Done
}

class ConfigEntry {
  key string
  value string
  @@sap.stream.Done
  @@sap.Description("Configuration entry")
}

class References {
  priority Priority @sap.Alias("p")
  size Size
  point Point @sap.Alias("pt")
  points Point[]
  maybe_point Point?
  entries map<string, ConfigEntry>
}
