// BEP-075: the streaming attributes belong to class declarations — a field's
// `@sap.stream.Done` / `@sap.stream.MustExist`, a class's own `@sap.stream.Done`. Anywhere
// else they would be accepted and silently ignored, so they are errors.

@sap.stream.Done
enum Status {
  @sap.stream.Done
  Active
  @sap.stream.MustExist
  Retired
}

@sap.stream.MustExist
class Envelope {
  body: string
}

// An interface is a contract, not a concrete data type: nothing is ever
// parsed or rendered *as* one, so no schema attribute has meaning on its
// fields.
interface Shaped {
  @sap.stream.Done
  label: string
  @sap.Alias(name = "w")
  weight: int
  @sap.Skip
  hidden: bool
}

// A streaming attribute takes effect at most once.
class Twice {
  @sap.stream.Done
  @sap.stream.Done
  body: string
}

// The `stream.` namespace is the compiler's: a name it does not define is a
// misspelling, not a pass-through annotation — on a block as on a field.
@stream.finished
class Misspelt {
  @stream.dne
  body: string
}
