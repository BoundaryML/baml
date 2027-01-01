// A function value inside a class (review/nested-functions.md). The class
// crosses by its fields; Go carries the field as the function value's Go
// function. Until the library lets a nested function value be called or
// sent back, Go refuses to send back an instance whose function field is
// set. The Go tests are in ../go/nested_functions_test.go.

@baml.bridge.Export
class Scaler {
  factor: int
  scale: (x: int) -> int throws never
}

@baml.bridge.Export
class Hooks {
  name: string
  on_event: ((message: string) -> null throws never)?
}

@baml.bridge.Export
function make_scaler(factor: int) -> Scaler {
  Scaler { factor: factor, scale: (x: int) -> int { x * factor } }
}

@baml.bridge.Export
function apply_scaler(s: Scaler, x: int) -> int {
  (s.scale)(x)
}

@baml.bridge.Export
function quiet_hooks(name: string) -> Hooks {
  Hooks { name: name, on_event: null }
}

@baml.bridge.Export
function hooks_name(h: Hooks) -> string {
  h.name
}

@baml.bridge.Export
function csv_first_cell(text: string) -> string {
  let reader = baml.csv.reader(text);
  match (reader.next()) {
    let record: baml.csv.Record => record.fields()[0],
    _ => "",
  }
}

// A csv reader whose `on_skip` callback is Go's: it lands in the reader's
// `_on_skip` field and crosses with the reader each time Go calls `next`.
@baml.bridge.Export
function csv_reader_with(
  text: string,
  on_skip: (e: baml.csv.Error) -> null throws never,
) -> baml.csv.Reader {
  baml.csv.reader(text, options = baml.csv.ReaderOptions { on_error: "skip", on_skip: on_skip })
}

@baml.bridge.Export
function record_fields(r: baml.csv.Record) -> string[] {
  r.fields()
}
