// BEP-075: the streaming attributes belong to class declarations — a field's
// `@sap.stream.Done` / `@sap.stream.MustExist`, a class's `@@sap.stream.Done`. Anywhere
// else they would be accepted and silently ignored, so they are errors.

enum Status {
  Active @sap.stream.Done
  Retired @sap.stream.MustExist
  @@sap.stream.Done
}

class Envelope {
  body string
  @@sap.stream.MustExist
}

// An interface is a contract, not a concrete data type: nothing is ever
// parsed or rendered *as* one, so no schema attribute has meaning on its
// fields.
interface Shaped {
  label: string @sap.stream.Done
  weight: int @sap.Alias(name = "w")
  hidden: bool @sap.Skip
}

// A streaming attribute takes effect at most once.
class Twice {
  body string @sap.stream.Done @sap.stream.Done
}

// The `stream.` namespace is the compiler's: a name it does not define is a
// misspelling, not a pass-through annotation — on a block as on a field.
class Misspelt {
  body string @stream.dne
  @@stream.finished
}
