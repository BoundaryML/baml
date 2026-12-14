// WHATWG URL parsing, normalization, host classification, relative resolution,
// origin comparison, query manipulation, and file-path conversion.
//
// `Url` and `Origin` are immutable value types — safe to share across `spawn`
// tasks and use as `map<baml.url.Url, V>` keys.

/// Why a URL operation failed.
enum ErrorKind {
    /// A relative URL input was passed without a `base` URL.
    RelativeWithoutBase,
    /// Relative resolution or a hierarchical `with_*` edit was attempted on an
    /// opaque cannot-be-a-base URL such as `mailto:` or `data:`.
    CannotBeABase,
    /// Invalid scheme syntax or a disallowed scheme transition.
    InvalidScheme,
    /// Empty host for a special scheme, failed IDNA conversion, or invalid
    /// domain or IP address.
    InvalidHost,
    /// Non-numeric port, port outside `0..=65535`, or port disallowed for this
    /// URL.
    InvalidPort,
    /// Another WHATWG URL syntax error.
    InvalidSyntax,
    /// Non-absolute path in `from_file_path`, or a non-file / non-local URL in
    /// `to_file_path`.
    InvalidFilePath,
    /// File-path conversion on a target without a host filesystem (for example,
    /// WebAssembly).
    Unsupported,
}

/// An error thrown by `baml.url` parsing, mutation, or conversion functions.
class Error {
    /// Machine-readable classification of the failure.
    kind: ErrorKind,
    /// Human-readable description of what went wrong.
    message: string,
    /// The input that caused the failure.
    input: string,

    implements root.ToString {
        function to_string(self) -> string throws never {
            self.message
        }
    }
}

/// A canonical ASCII domain host (IDNA/Punycode encoded, for example
/// `"xn--mnchen-3ya.de"`).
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

/// An IPv4 host address, stored as four octets (`0..=255`).
class Ipv4 {
    octets: (int, int, int, int),

    implements root.ToString {
        function to_string(self) -> string throws never {
            let (let a, let b, let c, let d) = self.octets;
            `${a}.${b}.${c}.${d}`
        }
    }

    implements root.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            self.octets == other.octets
        }

        function hash(self, state: root.hash.Hasher) -> void throws never {
            let (let a, let b, let c, let d) = self.octets;
            a.hash(state);
            b.hash(state);
            c.hash(state);
            d.hash(state);
        }
    }

    implements root.ops.Compare {
        function cmp(self, other: Self) -> root.ops.Ordering throws never {
            let (let a0, let a1, let a2, let a3) = self.octets;
            let (let b0, let b1, let b2, let b3) = other.octets;
            if (a0 != b0) {
                return a0.cmp(b0);
            }
            if (a1 != b1) {
                return a1.cmp(b1);
            }
            if (a2 != b2) {
                return a2.cmp(b2);
            }
            a3.cmp(b3)
        }
    }
}

/// An IPv6 host address, stored as eight 16-bit segments (`0..=65535`).
///
/// `to_string()` formats the bracketed URL host form (`"[::1]"`), while
/// `address()` returns the unbracketed RFC 5952 canonical address (`"::1"`).
class Ipv6 {
    segments: (int, int, int, int, int, int, int, int),

    /// Returns the unbracketed canonical IPv6 address (for example `"::1"` or
    /// `"2001:db8::1"`).
    function address(self) -> string throws never {
        let (
            let s0,
            let s1,
            let s2,
            let s3,
            let s4,
            let s5,
            let s6,
            let s7,
        ) = self.segments;
        _format_ipv6(s0, s1, s2, s3, s4, s5, s6, s7)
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
            let (
                let s0,
                let s1,
                let s2,
                let s3,
                let s4,
                let s5,
                let s6,
                let s7,
            ) = self.segments;
            s0.hash(state);
            s1.hash(state);
            s2.hash(state);
            s3.hash(state);
            s4.hash(state);
            s5.hash(state);
            s6.hash(state);
            s7.hash(state);
        }
    }

    implements root.ops.Compare {
        function cmp(self, other: Self) -> root.ops.Ordering throws never {
            let (
                let a0,
                let a1,
                let a2,
                let a3,
                let a4,
                let a5,
                let a6,
                let a7,
            ) = self.segments;
            let (
                let b0,
                let b1,
                let b2,
                let b3,
                let b4,
                let b5,
                let b6,
                let b7,
            ) = other.segments;
            if (a0 != b0) {
                return a0.cmp(b0);
            }
            if (a1 != b1) {
                return a1.cmp(b1);
            }
            if (a2 != b2) {
                return a2.cmp(b2);
            }
            if (a3 != b3) {
                return a3.cmp(b3);
            }
            if (a4 != b4) {
                return a4.cmp(b4);
            }
            if (a5 != b5) {
                return a5.cmp(b5);
            }
            if (a6 != b6) {
                return a6.cmp(b6);
            }
            a7.cmp(b7)
        }
    }
}

/// The parsed host of a URL: a domain name, an IPv4 address, or an IPv6 address.
type Host = Domain | Ipv4 | Ipv6;

/// The WHATWG origin of a `Url` — either a `(scheme, host, port)` tuple origin
/// or a unique opaque origin.
///
/// Tuple origins (`http`, `https`, `ws`, `wss`, `ftp`, and valid `blob:`)
/// compare equal when their `(scheme, host, port)` match. Opaque origins
/// (`file:`, `data:`, `mailto:`, and non-special schemes) each receive a unique
/// identity: `o == o` is `true`, while two distinct opaque origins never
/// compare equal and serialize as `"null"`.
rust "std_url" class Origin {
    /// Returns `true` if this is a `(scheme, host, port)` tuple origin.
    rust function is_tuple(self) -> bool throws never

    /// Returns `true` if this is an opaque origin.
    rust function is_opaque(self) -> bool throws never

    /// Returns the origin's scheme, or `null` if opaque.
    rust function scheme(self) -> string? throws never

    /// Returns the origin's parsed host, or `null` if opaque.
    //rust:gc
    rust function host(self) -> Host? throws never

    /// Returns the origin's serialized host string, or `null` if opaque.
    rust function host_str(self) -> string? throws never

    /// Returns the origin's port (including known default ports), or `null` if opaque.
    rust function port(self) -> int? throws never

    /// (internal) ASCII serialization of this origin (`"https://example.com"` or `"null"`).
    rust function _to_string(self) -> string throws never

    /// (internal) Origin equality check.
    //rust:gc
    rust function _eq(self, other: Origin) -> bool throws never

    /// (internal) Stable hash key bytes consistent with `_eq`.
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

/// An immutable WHATWG-parsed URL.
///
/// Construct one with `baml.url.parse`, `baml.url.try_parse`, or
/// `baml.url.from_file_path`. Every `with_*` method returns a new `Url` without
/// mutating `self`.
rust "std_url" class Url {
    // ─── Resolution and file conversion ──────────────────────────────────────

    /// Resolves `input` relative to `self` according to the WHATWG URL Standard.
    //rust:gc
    rust function join(self, input: string) -> Url throws Error

    /// Converts a local `file:` URL to an OS filesystem path string.
    ///
    /// Throws `ErrorKind.InvalidFilePath` if `self` is not a local `file:` URL,
    /// or `ErrorKind.Unsupported` on targets without a host filesystem.
    //rust:gc
    rust function to_file_path(self) -> string throws Error

    // ─── Component accessors ─────────────────────────────────────────────────

    /// The lowercase scheme without a trailing `":"` (for example `"https"`).
    rust function scheme(self) -> string throws never

    /// The percent-encoded username, or `""` if none is present.
    rust function username(self) -> string throws never

    /// The percent-encoded password, or `null` if none is present.
    rust function password(self) -> string? throws never

    /// The parsed host (`Domain | Ipv4 | Ipv6`), or `null` if absent.
    //rust:gc
    rust function host(self) -> Host? throws never

    /// The serialized host string (`"example.com"`, `"127.0.0.1"`, `"[::1]"`),
    /// or `null` if absent.
    rust function host_str(self) -> string? throws never

    /// The ASCII Punycode domain name when `host()` is `Domain`, else `null`.
    rust function domain(self) -> string? throws never

    /// The explicit non-default port, or `null` if absent or equal to the
    /// scheme's known default port.
    rust function port(self) -> int? throws never

    /// The explicit port, or the scheme's known default port (`80`, `443`, `21`),
    /// or `null` if neither applies.
    rust function port_or_known_default(self) -> int? throws never

    /// The WHATWG `Origin` of this URL.
    //rust:gc
    rust function origin(self) -> Origin throws never

    /// The path component (percent-encoded).
    rust function path(self) -> string throws never

    /// The raw percent-encoded path segments, or `null` if `cannot_be_a_base()`.
    rust function path_segments(self) -> string[]? throws never

    /// The raw query component without the leading `"?"`, or `null` if absent.
    /// A trailing `"?"` with nothing after it returns `""`.
    rust function query(self) -> string? throws never

    /// The `application/x-www-form-urlencoded` decoded `(key, value)` pairs in
    /// order, preserving duplicates.
    rust function query_pairs(self) -> (string, string)[] throws never

    /// The first decoded query value for `name`, or `null` if absent.
    rust function query_param(self, name: string) -> string? throws never

    /// The raw fragment without the leading `"#"`, or `null` if absent.
    rust function fragment(self) -> string? throws never

    /// Returns `true` if this URL cannot be a base for relative URLs (for
    /// example `mailto:` or `data:`).
    rust function cannot_be_a_base(self) -> bool throws never

    /// The canonical WHATWG serialization of this URL (same as `to_string()`).
    rust function as_str(self) -> string throws never

    // ─── Immutable builders ──────────────────────────────────────────────────

    /// Returns a new `Url` with its scheme replaced by `scheme`.
    //rust:gc
    rust function with_scheme(self, scheme: string) -> Url throws Error

    /// Returns a new `Url` with its username replaced by `username`.
    //rust:gc
    rust function with_username(self, username: string) -> Url throws Error

    /// Returns a new `Url` with its password set to `password` (or cleared when `null`).
    //rust:gc
    rust function with_password(self, password: string?) -> Url throws Error

    /// Returns a new `Url` with its host set to `host` (or cleared when `null`).
    //rust:gc
    rust function with_host(self, host: string?) -> Url throws Error

    /// Returns a new `Url` with its port set to `port` (or cleared when `null`).
    ///
    /// Throws `ErrorKind.InvalidPort` if `port` is outside `0..=65535` or
    /// disallowed for this URL; default ports are normalized to `null`.
    //rust:gc
    rust function with_port(self, port: int?) -> Url throws Error

    /// Returns a new `Url` with its path replaced by `path`.
    ///
    /// Throws `ErrorKind.CannotBeABase` if `self.cannot_be_a_base()` is `true`.
    //rust:gc
    rust function with_path(self, path: string) -> Url throws Error

    /// Returns a new `Url` with its raw query set to `query` (or cleared when `null`).
    //rust:gc
    rust function with_query(self, query: string?) -> Url throws never

    /// Returns a new `Url` whose query is replaced with the form-urlencoded
    /// `pairs`. Passing `[]` clears the query to `null`.
    //rust:gc
    rust function with_query_pairs(self, pairs: (string, string)[]) -> Url throws never

    /// Returns a new `Url` with `(key, value)` appended to its form-urlencoded query.
    //rust:gc
    rust function append_query_pair(self, key: string, value: string) -> Url throws never

    /// Returns a new `Url` with its fragment set to `fragment` (or cleared when `null`).
    //rust:gc
    rust function with_fragment(self, fragment: string?) -> Url throws never

    /// (internal) Canonical URL equality check.
    //rust:gc
    rust function _eq(self, other: Url) -> bool throws never

    /// (internal) Canonical URL ordering comparison.
    //rust:gc
    rust function _cmp(self, other: Url) -> root.ops.Ordering throws never

    implements root.ToString {
        function to_string(self) -> string throws never {
            self.as_str()
        }
    }

    implements root.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            self._eq(other)
        }

        function hash(self, state: root.hash.Hasher) -> void throws never {
            self.as_str().hash(state)
        }
    }

    implements root.ops.Compare {
        function cmp(self, other: Self) -> root.ops.Ordering throws never {
            self._cmp(other)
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
                string => {
                    _parse(j, null) catch (_) {
                        Error { message } => {
                            throw root.json.DecodeError {
                                message: message,
                                path: "",
                            };
                        },
                    }
                },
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
            _parse(shape, null) catch (_) {
                Error { message } => {
                    throw root.json.DecodeError {
                        message: message,
                        path: "",
                    };
                },
            }
        }
    }

    @@description("A URL, for example https://example.com/path")
}

// ─── Namespace functions ─────────────────────────────────────────────────────

/// Parses `input` according to the WHATWG URL Standard, optionally resolving it
/// against `base`.
function parse(input: string, base: Url? = null) -> Url throws Error {
    _parse(input, base)
}

/// Parses `input` (optionally against `base`), returning `null` instead of
/// throwing if the input is not a valid URL.
function try_parse(input: string, base: Url? = null) -> Url? throws never {
    _try_parse(input, base)
}

/// Returns `true` if `input` parses as a valid WHATWG URL (optionally against
/// `base`).
function is_valid(input: string, base: Url? = null) -> bool throws never {
    _is_valid(input, base)
}

/// (internal) `parse` with default `base` resolved.
//rust:gc
rust "std_url" function _parse(input: string, base: Url?) -> Url throws Error

/// (internal) `try_parse` with default `base` resolved.
//rust:gc
rust "std_url" function _try_parse(input: string, base: Url?) -> Url? throws never

/// (internal) `is_valid` with default `base` resolved.
//rust:gc
rust "std_url" function _is_valid(input: string, base: Url?) -> bool throws never

/// Parses a URL host string into `Domain`, `Ipv4`, or `Ipv6`.
//rust:gc
rust "std_url" function parse_host(input: string) -> Host throws Error

/// Converts an absolute OS filesystem path into a `file:` URL.
///
/// Throws `ErrorKind.InvalidFilePath` if `path` is not absolute, or
/// `ErrorKind.Unsupported` on targets without a host filesystem.
//rust:gc
rust "std_url" function from_file_path(path: string) -> Url throws Error

/// Percent-encodes `input`, leaving only RFC 3986 unreserved characters
/// (`A-Za-z0-9-._~`) unescaped.
rust "std_url" function percent_encode(input: string) -> string throws never

/// Percent-decodes `input` as lossy UTF-8 (invalid byte sequences become U+FFFD).
rust "std_url" function percent_decode(input: string) -> string throws never

/// Percent-decodes `input` into raw bytes.
rust "std_url" function percent_decode_bytes(input: string) -> uint8array throws never

/// Encodes `(key, value)` pairs as `application/x-www-form-urlencoded`.
rust "std_url" function form_urlencode(pairs: (string, string)[]) -> string throws never

/// Decodes an `application/x-www-form-urlencoded` string into `(key, value)` pairs.
rust "std_url" function form_urldecode(input: string) -> (string, string)[] throws never

/// (internal) Formats eight 16-bit IPv6 segments into an unbracketed canonical
/// RFC 5952 / WHATWG IPv6 address string.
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
