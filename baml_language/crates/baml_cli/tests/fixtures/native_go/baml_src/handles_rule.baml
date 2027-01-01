// Only a `rust class` crosses as a handle; every other class crosses by its
// fields, underscore fields included (review/handles-rule.md). The Go tests
// are in ../go/handles_rule_test.go.

@baml.bridge.Export
class Secret {
  name: string
  _token: string
}

@baml.bridge.Export
function secret_token(s: Secret) -> string {
  s._token
}

@baml.bridge.Export
function secret_echo(s: Secret) -> Secret {
  s
}

@baml.bridge.Export
function secret_make(name: string, token: string) -> Secret {
  Secret { name: name, _token: token }
}

// baml.sys.sleep with a Duration from the host or from the standard library.
@baml.bridge.Export
function sleep_for(d: baml.time.Duration) -> bigint {
  baml.sys.sleep(d);
  d.to_milliseconds()
}

@baml.bridge.Export
function duration_from_ms(ms: int) -> baml.time.Duration {
  baml.time.Duration.from_milliseconds(ms)
}

@baml.bridge.Export
function duration_echo(d: baml.time.Duration) -> baml.time.Duration {
  d
}

@baml.bridge.Export
function instant_from_ms(ms: int) -> baml.time.Instant {
  baml.time.Instant.from_timestamp_milliseconds(0n + ms)
}

@baml.bridge.Export
function instant_echo(t: baml.time.Instant) -> baml.time.Instant {
  t
}

@baml.bridge.Export
function instant_ms(t: baml.time.Instant) -> bigint {
  t.to_timestamp_milliseconds()
}

// http.Response: plain fields, and `_body` (a rust class) a handle that
// text() reads.
@baml.bridge.Export
function http_get(url: string) -> baml.http.Response {
  baml.http.fetch(url)
}

@baml.bridge.Export
function response_text(r: baml.http.Response) -> string {
  r.text()
}
