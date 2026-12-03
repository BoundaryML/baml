# The boundary byte format

This is the contract between a compiled BAML library and its hosts. Host code
(hand-written or generated) encodes arguments and decodes results with it. The
library never trusts the bytes it receives: anything malformed ends the call
with status `Refused` and a message.

Format version: **1** (reported as `"format": 1` by `baml_lib_describe`).

## Conventions

- All integers are little-endian.
- `u8`, `u32`, `u64`, `i64`: fixed-size integers.
- `f64`: IEEE-754 bits as a `u64`.
- `len`: a `u32` byte or element count.
- `bytes(n)`: `n` raw bytes.
- Function ids and type ids are positions in the lists returned by
  `baml_lib_describe`. They are stable for one build of a library.
- Values nest at most **256** levels deep. Deeper values are refused in both
  directions.

## Two forms

A value is written in one of two forms.

- **Typed form**: both sides know the static type, so nothing about the type
  is written. Used wherever the type is known: parameters, results, class
  fields, list elements, map keys and values.
- **Self-describing form**: the value starts with a tag byte that says what it
  is. Used where the static type is `unknown` or an interface, for thrown
  values, and (host → library only) where the static type is a union.

## Typed form

| Static type | Bytes |
|---|---|
| `int` | `i64` |
| `float` | `f64` |
| `bool` | `u8`: `0` or `1` (anything else is refused) |
| `null` | nothing |
| literal (`"a"`, `3`, `true`, `1.5`) | nothing (the type says the value) |
| `string` | `len`, then `bytes(len)` of UTF-8 (invalid UTF-8 is refused) |
| `uint8array` | `len`, then `bytes(len)` |
| `bigint` | `u8` sign (`1` = negative), `len`, then `bytes(len)`: magnitude, little-endian. The library writes the shortest magnitude (no trailing zero bytes; zero has length 0) and accepts any length |
| class `C` | each declared field, in declaration order, in its typed form (no names, no count) |
| enum `E` | `u32` variant index (declaration order, as listed by `describe`) |
| `T?` | `u8` present (`0` or `1`), then `T` when present |
| `T[]` | `len` elements, then each element as `T` |
| `map<K, V>` | `len` entries, then for each entry `K` then `V` (insertion order) |
| `(A, B, ...)` | each item in order (no count) |
| union `A \| B \| ...`, library → host | `u32` member index (order as listed by `describe`), then the value as that member |
| union, host → library | the self-describing form (the library picks the member, see below) |
| `unknown`, interface | the self-describing form |
| function, future, type, files, sockets, tokens | not supported yet (they need handles); refused |

Example: `Person { name: "Ada", age: 36 }`

```
03 00 00 00  41 64 61                 name: len 3, "Ada"
24 00 00 00 00 00 00 00               age: 36
```

## Self-describing form

A tag byte, then:

| Tag | Value | Then |
|---|---|---|
| 0 | null | nothing |
| 1 | bool | `u8` |
| 2 | int | `i64` |
| 3 | float | `f64` |
| 4 | string | `len`, UTF-8 bytes |
| 5 | uint8array | `len`, bytes |
| 6 | bigint | as the typed form |
| 7 | list | `len`, then each element self-describing |
| 8 | map | `len`, then each key and value self-describing |
| 9 | tuple | `len`, then each item self-describing |
| 10 | instance of a listed class | `u32` type id, then the fields in the **typed** form |
| 11 | value of a listed enum | `u32` type id, `u32` variant index |
| 12 | handle | reserved (step 2); refused today |
| 13 | instance of a class that is not listed | class name (`len`, UTF-8), `len` field count, then per field: name (`len`, UTF-8) and the value self-describing. Library → host only (thrown runtime errors, for example) |
| 14 | value of an enum that is not listed | enum name, variant name (each `len`, UTF-8). Library → host only |

Class names of tags 13 and 14 are `package.Name` for library types
(`baml.Exit`) and `Name` for the program's own types.

## Arguments

The argument bytes of a call are the parameters in order, each preceded by a
presence byte:

- `1`, then the value in its typed form;
- `0`: the argument is omitted. Allowed only for a parameter with a default
  (`has_default` in `describe`); the function then uses its default.

Too few arguments, an omitted argument without a default, or bytes left over
after the last argument are refused.

### Union arguments (step 1 rule)

A union-typed argument (or field, or element) is sent self-describing. The
library picks the member whose type is the value's own type: an `int` goes to
an `int` member (or a literal member with the same value), an instance of class
`C` (tag 10) goes to the `C` member, a list goes to the only list member, and
so on. Members `unknown` and interfaces are tried last. A value that matches no
member is refused; a list, map or tuple that matches several members (for
example `int[] | string[]`) is refused as ambiguous. The full rule of today's
SDK (shape, conversion, fewest omitted fields) comes in step 2.

## Results

Each finished call has a status and bytes:

| Status | Code | Bytes |
|---|---|---|
| Returned | 0 | the result in the typed form of the return type |
| Threw | 1 | the thrown value, self-describing |
| Panicked | 2 | the panic value, self-describing. Runtime panics (division by zero, index out of bounds) are panic-marked strings |
| Exited | 3 | the code passed to `baml.sys.exit`, as `i64` |
| Cancelled | 4 | nothing. Reported whenever the host cancelled the call, even if BAML code caught the cancellation and returned |
| TimedOut | 5 | nothing (deadlines are refused until step 2) |
| Refused | 6 | a UTF-8 message, not length-prefixed. Arguments the library refused, or a result or thrown value it could not copy (a cycle, more than 256 levels, a value that needs a handle). In the second case the function did run |

## Limits and checks

- Every length is checked against the bytes left before anything is
  allocated. A count of zero-byte values (`null[]`, a list of empty classes) is
  bounded by the input size plus 65,536.
- A value that contains itself (a cycle) cannot be copied and is refused. A
  value shared twice without a cycle is copied twice.
- Results are snapshots. A result shared with tasks the call left running may
  change while it is copied; the copy is memory-safe but may mix old and new
  contents.
