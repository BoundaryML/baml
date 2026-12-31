class PatternRecord {
  id: int
  label: string
}

class PatternEnvelope {
  record: PatternRecord
  tags: string[]
}

class Destructure {
  field: string
}

type PatternInput = string | int | float | bool | null | PatternRecord | PatternEnvelope | Destructure | string[]
type PatternCallback = (int) -> int;

function classify_status(status: string, fallback: string?) -> string {
  match status {
    "accept" => "accepted",
    "retry" if env.SHOULD_RETRY => "retrying",
    _ => match (fallback) {
      null => "missing fallback",
      _ => "fallback",
    },
  }
}

function classify_input(input: PatternInput) -> string {
  match (input) {
    string => "text",
    int | float => "number",
    bool => {
      own matched = input;
    },
    null => "empty",
    PatternRecord? => "record-ish",
    root.matching.PatternRecord => "namespaced record",
    map<string, PatternRecord[]> => "record map",
    own PatternRecord { id, label } => label,
    own PatternRecord { id: record_id, label: _: string } => record_id,
    own x: own y: own z: own Destructure { field } => field,
    own PatternEnvelope { record: PatternRecord { label: name }, tags } => name,
    own name.space.PatternEnvelope { record } => "namespaced destructure",
    own [first, _: string, ..rest]: string[] => first,
    own [head, ..tail]: string[] => head,
    [..] => "rest only",
    _ => "unknown",
  }
}

function bind_in_block(input: PatternInput) -> string {
  own value = input;
  own text: string = "value";
  own rendered = root.format(input, baml.defaults.label);
  own converted = root.convert<map<string, PatternInput>, string>(input);
  own recovered = root.fetch(input) catch (e) {
    _ => {
      own fallback = baml.default_value();
      fallback
    }
  }
  own Destructure { field } = input
  own [first, ..rest]: string[] = ["value"]
  own x: own y: own z: own Destructure { field } = input
  if own Destructure { field } = input {
    return field;
  } else if root.has_fallback(input) {
    return root.fallback(input);
  } else {
    return baml.default_value();
  }
  if own Destructure { field } = input {
    return field;
  } else {
    return baml.default_value();
  }
  if rendered != "" {
    return rendered;
  }
}

function loop_patterns(inputs: PatternInput[], rows: string[][]) -> string {
  own rendered = "";
  for (own item in inputs) {
    if own Destructure { field } = item {
      rendered += field;
    } else {
      continue;
    }
  }
  for own [first, ..rest]: string[] in rows {
    rendered += first;
  }
  for (own i = 0; i < 3; i += 1) {
    rendered += "!";
  }
  while (rendered != "") {
    break;
  }
  while own Destructure { field } = root.next(inputs) {
    rendered += field;
    break;
  }
  return rendered;
}

function classify_binding(input: PatternInput, callback: PatternCallback) -> string {
  match (input) {
    own text: string => text,
    own record: PatternRecord => record.label,
    (own n: int) | (own n: int) => "integer",
    own value => "bound fallback",
    own _ => "wildcard binding",
  }

  match (callback) {
    own f: (int) -> int => "callable",
    _ => "not callable",
  }
}
