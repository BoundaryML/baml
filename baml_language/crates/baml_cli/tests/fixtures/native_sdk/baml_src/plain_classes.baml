// The handle rule: only what cannot be copied is a handle (a Rust-backed
// class, a function value, a future). A class with an underscore field
// crosses by its fields, underscore fields included.

class Sealed {
  _key: string
  label: string
}

function echo_sealed(s: Sealed) -> Sealed {
  s
}

function sealed_key(s: Sealed) -> string {
  s._key
}

function make_sealed(key: string, label: string) -> Sealed {
  Sealed { _key: key, label: label }
}

// A standard-library class with an underscore field: a time value.
function echo_duration(d: baml.time.Duration) -> baml.time.Duration {
  d
}

function duration_ms(d: baml.time.Duration) -> bigint {
  d.to_milliseconds()
}

// `http.Response`: plain fields, and a Rust-backed body (a handle field).
function fetch_url(url: string) -> baml.http.Response {
  baml.http.fetch(url)
}

function response_text(r: baml.http.Response) -> string {
  r.text()
}
