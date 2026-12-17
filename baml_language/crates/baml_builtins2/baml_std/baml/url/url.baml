// WHATWG URL parsing, normalization, host classification, relative resolution,
// origin comparison, query manipulation, and file-path conversion.

/// Why a URL operation failed.
enum ErrorKind {
    RelativeWithoutBase,
    CannotBeABase,
    InvalidScheme,
    InvalidHost,
    InvalidPort,
    InvalidSyntax,
    InvalidFilePath,
    Unsupported,
}

/// An error thrown by `baml.url` parsing, mutation, or conversion functions.
class Error {
    kind: ErrorKind,
    message: string,
    input: string,

    implements root.ToString {
        function to_string(self) -> string throws never {
            self.message
        }
    }
}

function _hash_ints(xs: int[], state: root.hash.Hasher) -> void throws never {
    for (let x in xs) {
        x.hash(state);
    }
}

function _cmp_ints(a: int[], b: int[]) -> root.ops.Ordering throws never {
    let i = 0;
    while (i < a.length()) {
        if (a[i] != b[i]) {
            return a[i].cmp(b[i]);
        }
        i += 1;
    }
    root.ops.Ordering.Equal
}

/// A canonical ASCII domain host (IDNA/Punycode encoded, e.g. `"xn--mnchen-3ya.de"`).
class Domain {
    name: string,

    implements root.ToString {
        function to_string(self) -> string throws never {
            self.name
        }
    }

    implements root.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            self.name == other.name
        }

        function hash(self, state: root.hash.Hasher) -> void throws never {
            self.name.hash(state)
        }
    }

    implements root.ops.Compare {
        function cmp(self, other: Self) -> root.ops.Ordering throws never {
            self.name.cmp(other.name)
        }
    }
}

/// An IPv4 host address stored as four octets (`0..=255`).
class Ipv4 {
    octets: (int, int, int, int),

    implements root.ToString {
        function to_string(self) -> string throws never {
            let o = self.octets;
            `${o.0}.${o.1}.${o.2}.${o.3}`
        }
    }

    implements root.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            self.octets == other.octets
        }

        function hash(self, state: root.hash.Hasher) -> void throws never {
            let o = self.octets;
            _hash_ints([o.0, o.1, o.2, o.3], state)
        }
    }

    implements root.ops.Compare {
        function cmp(self, other: Self) -> root.ops.Ordering throws never {
            let a = self.octets;
            let b = other.octets;
            _cmp_ints([a.0, a.1, a.2, a.3], [b.0, b.1, b.2, b.3])
        }
    }
}

/// An IPv6 host address stored as eight 16-bit segments (`0..=65535`).
/// `to_string()` returns bracketed `"[::1]"`; `address()` returns unbracketed `"::1"`.
class Ipv6 {
    segments: (int, int, int, int, int, int, int, int),

    /// Unbracketed canonical RFC 5952 IPv6 address (e.g. `"::1"`, `"2001:db8::1"`).
    function address(self) -> string throws never {
        let s = self.segments;
        _format_ipv6(s.0, s.1, s.2, s.3, s.4, s.5, s.6, s.7)
    }

    implements root.ToString {
        function to_string(self) -> string throws never {
            "[" + self.address() + "]"
        }
    }

    implements root.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            self.segments == other.segments
        }

        function hash(self, state: root.hash.Hasher) -> void throws never {
            let s = self.segments;
            _hash_ints([s.0, s.1, s.2, s.3, s.4, s.5, s.6, s.7], state)
        }
    }

    implements root.ops.Compare {
        function cmp(self, other: Self) -> root.ops.Ordering throws never {
            let a = self.segments;
            let b = other.segments;
            _cmp_ints([a.0, a.1, a.2, a.3, a.4, a.5, a.6, a.7], [
                b.0,
                b.1,
                b.2,
                b.3,
                b.4,
                b.5,
                b.6,
                b.7,
            ])
        }
    }
}

/// The parsed host of a URL.
type Host = Domain | Ipv4 | Ipv6;

function _host_to_str(h: Host?) -> string? throws never {
    match (h) {
        let d: Domain => d.name,
        let v4: Ipv4 => v4.to_string(),
        let v6: Ipv6 => v6.to_string(),
        null => null,
    }
}

/// The WHATWG origin of a `Url` — either a `(scheme, host, port)` tuple origin
/// or a unique opaque origin (`"null"`).
rust "std_url" class Origin {
    rust function is_tuple(self) -> bool throws never

    function is_opaque(self) -> bool throws never {
        !self.is_tuple()
    }

    rust function scheme(self) -> string? throws never

    //rust:allow_object_writes
    rust function host(self) -> Host? throws never

    function host_str(self) -> string? throws never {
        _host_to_str(self.host())
    }

    rust function port(self) -> int? throws never

    rust function _to_string(self) -> string throws never

    //rust:allow_object_writes
    rust function _eq(self, other: Origin) -> bool throws never

    rust function _hash_key(self) -> uint8array throws never

    implements root.ToString {
        function to_string(self) -> string throws never {
            self._to_string()
        }
    }

    implements root.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            self._eq(other)
        }

        function hash(self, state: root.hash.Hasher) -> void throws never {
            state.write(self._hash_key())
        }
    }
}

function _parse_for_decode(input: string) -> Url throws root.json.DecodeError {
    _parse(input, null) catch (_) {
        Error { message } => {
            throw root.json.DecodeError {
                message: message,
                path: "",
            };
        },
    }
}

/// An immutable WHATWG-parsed URL.
rust "std_url" class Url {
    function join(self, input: string) -> Url throws Error {
        _parse(input, self)
    }

    /// Converts a local `file:` URL to an OS filesystem path string.
    //rust:allow_object_writes
    rust function to_file_path(self) -> string throws Error

    rust function scheme(self) -> string throws never

    rust function username(self) -> string throws never

    rust function password(self) -> string? throws never

    //rust:allow_object_writes
    rust function host(self) -> Host? throws never

    function host_str(self) -> string? throws never {
        _host_to_str(self.host())
    }

    function domain(self) -> string? throws never {
        match (self.host()) {
            let d: Domain => d.name,
            _ => null,
        }
    }

    rust function port(self) -> int? throws never

    rust function port_or_known_default(self) -> int? throws never

    //rust:allow_object_writes
    rust function origin(self) -> Origin throws never

    rust function path(self) -> string throws never

    rust function path_segments(self) -> string[]? throws never

    rust function query(self) -> string? throws never

    function query_pairs(self) -> (string, string)[] throws never {
        match (self.query()) {
            let q: string => form_urldecode(q),
            null => [],
        }
    }

    function query_param(self, name: string) -> string? throws never {
        for (let pair in self.query_pairs()) {
            if (pair.0 == name) {
                return pair.1;
            }
        }
        null
    }

    rust function fragment(self) -> string? throws never

    rust function cannot_be_a_base(self) -> bool throws never

    rust function as_str(self) -> string throws never

    //rust:allow_object_writes
    rust function with_scheme(self, scheme: string) -> Url throws Error

    //rust:allow_object_writes
    rust function with_username(self, username: string) -> Url throws Error

    //rust:allow_object_writes
    rust function with_password(self, password: string?) -> Url throws Error

    //rust:allow_object_writes
    rust function with_host(self, host: string?) -> Url throws Error

    //rust:allow_object_writes
    rust function with_port(self, port: int?) -> Url throws Error

    //rust:allow_object_writes
    rust function with_path(self, path: string) -> Url throws Error

    //rust:allow_object_writes
    rust function with_query(self, query: string?) -> Url throws never

    function with_query_pairs(self, pairs: (string, string)[]) -> Url throws never {
        if (pairs.length() == 0) {
            return self.with_query(null);
        }
        self.with_query(form_urlencode(pairs))
    }

    function append_query_pair(self, key: string, value: string) -> Url throws never {
        let encoded = form_urlencode([(key, value)]);
        match (self.query()) {
            let q: string => if (q == "") {
                self.with_query(encoded)
            } else {
                self.with_query(`${q}&${encoded}`)
            },
            null => self.with_query(encoded),
        }
    }

    //rust:allow_object_writes
    rust function with_fragment(self, fragment: string?) -> Url throws never

    implements root.ToString {
        function to_string(self) -> string throws never {
            self.as_str()
        }
    }

    implements root.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            self.as_str() == other.as_str()
        }

        function hash(self, state: root.hash.Hasher) -> void throws never {
            self.as_str().hash(state)
        }
    }

    implements root.ops.Compare {
        function cmp(self, other: Self) -> root.ops.Ordering throws never {
            self.as_str().cmp(other.as_str())
        }
    }

    implements root.ToJson {
        function to_json(self) -> root.json.json throws never {
            self.as_str()
        }
    }

    implements root.FromJson {
        function from_json(j: root.json.json) -> Self throws root.json.DecodeError {
            match (j) {
                string => _parse_for_decode(j),
                _ => {
                    throw root.json.DecodeError {
                        message: "Expected URL string",
                        path: "",
                    };
                },
            }
        }
    }

    implements root.FromLlmOutput {
        type Shape = string;

        function from_llm_output(shape: string) -> Self throws root.json.DecodeError {
            _parse_for_decode(shape)
        }
    }

    @@description("A URL, for example https://example.com/path")
}

/// Parses `input` according to the WHATWG URL Standard, optionally resolving against `base`.
function parse(input: string, base: Url? = null) -> Url throws Error {
    _parse(input, base)
}

/// Parses `input` (optionally against `base`), returning `null` if invalid.
function try_parse(input: string, base: Url? = null) -> Url? throws never {
    _parse(input, base) catch (_) {
        Error => null,
    }
}

/// Returns `true` if `input` parses as a valid WHATWG URL (optionally against `base`).
function is_valid(input: string, base: Url? = null) -> bool throws never {
    try_parse(input, base = base) != null
}

//rust:allow_object_writes
rust "std_url" function _parse(input: string, base: Url?) -> Url throws Error

/// Parses a URL host string into `Domain`, `Ipv4`, or `Ipv6`.
//rust:allow_object_writes
rust "std_url" function parse_host(input: string) -> Host throws Error

/// Converts an absolute OS filesystem path into a `file:` URL.
//rust:allow_object_writes
rust "std_url" function from_file_path(path: string) -> Url throws Error

/// Percent-encodes `input`, leaving only RFC 3986 unreserved characters (`A-Za-z0-9-._~`) unescaped.
rust "std_url" function percent_encode(input: string) -> string throws never

/// Percent-decodes `input` as lossy UTF-8 (invalid bytes become U+FFFD).
rust "std_url" function percent_decode(input: string) -> string throws never

/// Percent-decodes `input` into raw bytes.
rust "std_url" function percent_decode_bytes(input: string) -> uint8array throws never

/// Encodes `(key, value)` pairs as `application/x-www-form-urlencoded`.
rust "std_url" function form_urlencode(pairs: (string, string)[]) -> string throws never

/// Decodes an `application/x-www-form-urlencoded` string into `(key, value)` pairs.
rust "std_url" function form_urldecode(input: string) -> (string, string)[] throws never

rust "std_url" function _format_ipv6(
    s0: int,
    s1: int,
    s2: int,
    s3: int,
    s4: int,
    s5: int,
    s6: int,
    s7: int,
) -> string throws never
