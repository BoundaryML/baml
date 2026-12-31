type HiddenHandler = (value: int) -> int throws never

class Holder {
  cb: (value: int) -> int throws never
}

function accept_hidden(cb: HiddenHandler) -> int {
  cb(1)
}

function nested_position(cb: ((value: int) -> int throws never) -> int) -> int {
  let inner = (value: int) -> int throws string {
    throw "boom"
  }
  cb(inner)
}

function risky(value: int) -> int throws string {
  throw "boom"
}

function fail_hidden() -> int {
  accept_hidden(risky)
}

function fail_stored() -> Holder {
  Holder { cb: risky }
}

function fail_returned() -> (value: int) -> int throws never {
  let local = (value: int) -> int throws string {
    throw "boom"
  }
  local
}
