# bex2_boundary

A compiled BAML program as a shared library. `baml pack --native --shared`
links the program with this crate's static library; any host language calls
it through the plain C functions declared in `baml_lib.h`. Data crosses as
bytes in both directions, in the format below; the host never touches BAML
memory. `hosts/python_ctypes.py` is a small hand-written host.

# The byte format

This is the contract between a compiled BAML library and its hosts. Host code
(hand-written or generated) encodes arguments and decodes results with it. The
library never trusts the bytes it receives: anything malformed ends the call
with status `Refused` and a message.

Format version: **2** (reported as `"format": 2` by `baml_lib_describe`).

## Conventions

- All integers are little-endian.
- `u8`, `u32`, `u64`, `i64`: fixed-size integers.
- `f64`: IEEE-754 bits as a `u64`.
- `len`: a `u32` byte or element count.
- `bytes(n)`: `n` raw bytes.
- Function ids and type ids are positions in the lists returned by
  `baml_lib_describe`. They are stable for one build of a library.
- Values nest at most **256** levels deep. Deeper values are refused in both
  directions. Every value counts one level below the value that holds it: list
  elements, map keys and values, tuple items, class fields, and also the inner
  value of an optional or a union in a typed position. A self-describing value
  counts one level per tag.
- Every type a signature can carry is listed by `describe`: the program's own
  classes and enums, and those of other packages (`baml.time.Duration`) that an
  exported signature names, with their qualified names.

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
| `bool` | `u8`: `0` or `1` (anything else is refused; the same holds for every byte below that is described as 0 or 1) |
| `null` | nothing |
| literal (`"a"`, `3`, `true`, `1.5`) | nothing (the type says the value) |
| bigint literal (`5n`; `describe`: `{"kind": "literal", "value": "5", "bigint": true}`, the value in decimal) | as `bigint`. Host → library, any other value is refused |
| `string` | `len`, then `bytes(len)` of UTF-8 (invalid UTF-8 is refused) |
| `uint8array` | `len`, then `bytes(len)` |
| `bigint` | `u8` sign (`0` or `1` = negative), `len`, then `bytes(len)`: magnitude, little-endian. The library writes the shortest magnitude (no trailing zero bytes; zero has length 0) and accepts any length |
| class `C` | each declared field, in declaration order, in its typed form (no names, no count). Host → library, a generic class (`"type_params"` > 0 in `describe`) is refused, here and in tag 10: compiled code reads an instance's type arguments from the instance (a generic interface impl, `x is T`), and a host cannot give it any yet. An instance BAML built reaches a host through `unknown` (tag 10) but cannot be sent back |
| opaque class (`"kind": "opaque"` in `describe`: files, sockets, cancel tokens, and classes with a private field, whose name starts with `_`) | `u64` handle (see Handles). Host to library: the handle must name an instance of that class |
| enum `E` | `u32` variant index (declaration order, as listed by `describe`) |
| `T?` | `u8` present (`0` or `1`), then `T` when present |
| `T[]` | `len` elements, then each element as `T` |
| `map<K, V>` | `len` entries, then for each entry `K` then `V` (insertion order). Host to library: a repeated key keeps its first position and takes the last value. Keys must be hashable (strings, ints, bools, floats, enums); anything else is refused |
| `(A, B, ...)` | each item in order (no count) |
| union `A \| B \| ...`, library → host | `u32` member index (order as listed by `describe`), then the value as that member. The index is the first member, in that order, that accepts the value (so `string \| "a"` reports `"a"` as the `string` member) |
| union, host → library | either the self-describing form (the library picks the member, see Union arguments), or tag `16`, the `u32` member index (order as listed by `describe`), then the value in that member's typed form. A host that knows the member uses the second: it is never ambiguous, and the library still checks the value against the member |
| `unknown`, interface | the self-describing form |
| erased (`"kind": "erased"`: a type parameter, the self-reference of a recursive alias, a resource or prompt type) | host → library: refused, whatever the value. Compiled code still assumes the declared type there, which the library cannot know (a `Box<T>`'s field `value`, read as a `Person` by `Box<Person>` code). Library → host: the value's own type decides (the self-describing form), which is always safe to read; such values reach a host only through `unknown` |
| function, library → host | `u64` handle |
| function, host → library | `u8` kind, then `u64`: kind `0` = a handle the host got from the library (it must name a function issued under exactly this type, see Handles); kind `1` = a host function id (see Host functions) |
| future | `u64` handle (both directions; host to library it must name a future) |
| type | refused |

`baml pack --shared` leaves out of the library (with a warning; it fails when
such a function is named with `-f`):

- every generic function (a host cannot pass type arguments yet);
- every function whose parameters or result reach a generic class or an
  erased type, through type arguments, class fields (of classes that are not
  opaque), lists, maps, optionals, tuples, unions or interface type
  arguments. This includes anything that reaches `json`, which is a
  recursive alias.

An interface-typed or `unknown` parameter stays: the library checks the
value it gets at run time, and refuses a generic instance there.

The typed form depends on the direction in one place: a union inside it is a
member index plus the value from library to host, and a self-describing value
from host to library. This holds at any depth, including the fields of a tag
10 instance.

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
| 12 | handle | `u64` handle, then `u8` kind: `0` function, `1` future, `2` object. Same layout both ways; the library ignores the kind it receives. Host → library, a function or future handle is refused here (it carries no type to check, see Handles). Instances of listed opaque classes use tag 10 instead (type id, then the handle) |
| 15 | host function | `u64` host function id. Host → library only, and refused wherever the value is self-describing (it has no declared function type there) |
| 16 | union member | `u32` member index, then the value in that member's typed form. Host → library only, and only where the declared type is a union (see the typed form) |
| 13 | instance of a class that is not listed | class name (`len`, UTF-8), `len` field count, then per field: name (`len`, UTF-8) and the value self-describing. Library → host only (thrown runtime errors, for example) |
| 14 | value of an enum that is not listed | enum name, variant name (each `len`, UTF-8). Library → host only |

Class names of tags 13 and 14 are qualified: `package.namespace.Name` for
library types (`baml.panics.UserPanic`) and `namespace.Name` for the program's
own types.

## Generic functions and methods

Generic functions, and methods of generic classes, are not exported: compiled
code assumes the type arguments of its caller, which a host cannot pass yet,
so their type parameters are erased types (see the typed form). `baml pack
--shared` leaves them out with a warning. `describe` still has the fields
for them (`type_params`, `type_param`, `generic`, `returns_type_param`,
`returns_generic`).

Methods of the project's classes are exported as `Class.method`; an instance
method's first parameter is `self`, sent in its typed form (a handle for an
opaque class).

## Handles

Values that cannot be copied cross as handles: function values, futures, and
instances of opaque classes. A handle is a number (`u64`, never 0), not a
pointer. It keeps its object alive and names the same object every time it is
passed back, including across garbage collections. Every time the library
returns such a value it creates a new handle, even for an object the host
already holds.

Function values and futures carry no type at run time, so the library
checks them against the type it issued them under: a handle for one is
accepted only as a whole parameter (not inside a list, a class or an
optional, and not where the value is self-describing) whose declared type is
the same type as the one it was issued under, which is the declared return
type when an exported function returned it as its whole result (parameter
names and throws types do not count). A function value or future returned
inside another value can be released, not called or passed back.

`baml_lib_release(handle)` forgets a handle. A released or unknown handle is
refused wherever it is used (status Refused, or `BAML_LIB_UNKNOWN_HANDLE` from
`release`); ids are never reused for another object. Handles a host never
releases live until `baml_lib_shutdown`. If the library fails to copy a result
after creating handles for parts of it, it releases them again.

## Calls through a function value

`baml_lib_call` / `baml_lib_call_sync` with target kind `1` and a handle that
names a function value. The argument bytes are a `u32` count, then that many
self-describing values (no presence bytes); the count must equal the
function's number of parameters, and each value is checked (and converted, as
for union arguments) against the declared parameter type. So only a function
value whose declared type is exact can be called: one returned as the whole
result of an exported function whose return type is a function type with no
type parameter, function value or future in it. The result (status Returned)
is one self-describing value.

## Host functions

A function-typed parameter can take a host function: kind `1`, then a `u64`
id the host chose. The library makes it a BAML closure. It is accepted only
where the parameter's function type is exact (no type parameter, function
value or future in it), because every answer is checked against it.

When BAML code calls it, the host gets a host call: an event of kind
`HOST_CALL` (or, while the call runs inside `baml_lib_call_sync`, that
function returns `BAML_LIB_HOST_CALL`). Its bytes are a `u32` count, then
the arguments, self-describing; it carries the host function id and a reply
id. The host answers with `baml_lib_host_reply` (or `baml_lib_reply_sync`):
status `0` with the result, or `1` with a value BAML code receives as thrown,
one self-describing value either way. A result that does not fit the declared
return type is thrown in BAML as an error. The BAML task waits for the
answer; cancelling the call (or its deadline) ends the wait with Cancelled
(or TimedOut), and a late answer is refused with `BAML_LIB_UNKNOWN_REPLY`.
When the collector frees the closure, the host gets `HOST_FN_DROPPED` with
the id, and may forget the function. Host functions need task switching
(aarch64 only for now).

## Failures nobody awaited

A task that a call spawned and that ended with an error nobody awaited is
reported as an `UNHANDLED` event: the call's id, status Threw or Panicked,
and the error, self-describing (status Refused and a message when the error
cannot be copied without a handle). The library knows nobody awaited it only
when the collector finds the task's future unreachable, so the event comes
after a collection, possibly long after the call returned. An awaited failure
never produces one. Tasks still referenced at shutdown are not reported.

## Nested unions and optionals

`describe` lists every union already flattened, with the rule the compiler
uses: members that are unions are inlined, `null` is taken out of the union
(from a `null` member, an optional member, or a nested union), duplicates
are dropped, and if `null` was there the whole union becomes optional: one
presence byte for the whole value, then the union of the rest. An optional
member's own union is not inlined: it stays one member. So:

| Declared | `describe` |
|---|---|
| `(int \| string)?` | `optional(union[int, string])` |
| `(int \| string) \| bool` | `union[int, string, bool]` |
| `(int \| string)? \| bool`, or an alias of it | `optional(union[union[int, string], bool])` |
| `int \| null \| string` | `optional(union[int, string])` |

Write what `describe` says; never a second presence byte inside a union.
Worked examples (`|` separates the parts; `i64(7)` is the 8 bytes of 7):

| Type and value | Host → library (an argument: presence byte `01` first) | Library → host |
|---|---|---|
| `(int \| string)?`, `7` | `01` `01` (present) `02 i64(7)` (self-describing), or `01` `01` `10 u32(0) i64(7)` (member form) | `01` `u32(0)` `i64(7)` |
| `(int \| string)?`, `null` | `01` `00` | `00` |
| `(int \| string)? \| bool`, `7` | `01` `01` `02 i64(7)`, or `01` `01` `10 u32(0)` `10 u32(0) i64(7)` (outer member 0, then inner member 0) | `01` `u32(0)` `u32(0)` `i64(7)` |
| same, `true` | `01` `01` `01 01`, or `01` `01` `10 u32(1) 01` | `01` `u32(1)` `01` |
| same, `null` | `01` `00` | `00` |
| class field `v: (int \| string)? \| bool`, `v = 7` | the field's bytes: `01` `02 i64(7)` (as above, without an argument's presence byte) | `01` `u32(0)` `u32(0)` `i64(7)` |
| list `((int \| string)? \| bool)[]`, `[7, true, null]` | `u32(3)` `01 02 i64(7)` `01 01 01` `00` | `u32(3)` `01 u32(0) u32(0) i64(7)` `01 u32(1) 01` `00` |
| `string[] \| int[]`, `[]` | self-describing `07 u32(0)` is ambiguous and refused; `10 u32(1) u32(0)` names `int[]` | `u32(0)` `u32(0)` (the first member that accepts it) |

## Arguments

The argument bytes of a call are the parameters in order, each preceded by a
presence byte:

- `1`, then the value in its typed form;
- `0`: the argument is omitted. Allowed only for a parameter with a default
  (`has_default` in `describe`); the function then uses its default.

Too few arguments, an omitted argument without a default, or bytes left over
after the last argument are refused.

### Union arguments

A union-typed argument (or field, or element) is sent self-describing, and the
library picks the member with the rule of today's SDK:

1. Rank each member by how the value's shape stands to it: *identity* (the
   value's own type: an `int` under `int` or a matching literal, a tag 10
   instance under its class, a handle under its class or `future`), *natural*
   (the structural type of its shape: a list under `T[]` or a tuple of the same
   length, a map under `map<K, V>`, a function handle under a function type),
   *open* (`unknown`, an interface), *conversion* (an `int` under `float` or
   `bigint`, a string under an enum that has a variant of that name, a map with
   string keys under a class whose fields they name).
2. Take the best rank in which some member fits the whole value (elements,
   fields and nested unions included).
3. Within that rank, members that build the same value count as one (`null`
   under `int? | string?`). Among different types, the value's natural type
   wins (`[1, 2]` under `int[] | float[]` is an `int[]`). Then the member that
   reads the fewest missing fields as `null` in a map-to-class conversion
   (`{"text": ...}` under `Note { text, meta: string? } | Tag { text }` is a
   `Tag`). Otherwise the value is ambiguous and refused (`[]` under
   `int[] | string[]`, a map that fits two classes alike).

A map converted to a class must name only fields of that class; a missing
field must accept `null`. An `int` is accepted by a `float` member only by
this conversion; a `float` never fits an `int`.

## Results

Each finished call has a status and bytes:

| Status | Code | Bytes |
|---|---|---|
| Returned | 0 | the result in the typed form of the return type |
| Threw | 1 | the thrown value, self-describing |
| Panicked | 2 | the panic value, self-describing: an instance of a `baml.panics` class (tag 10 when listed, else tag 13). The runtime raises some panics as message strings (index out of bounds, a missing map key, division by zero, stack overflow); the library reports them as tag 13 instances of their class with the fields the message carries: `IndexOutOfBounds { index, length }`, `MapKeyNotFound { key }`, `DivisionByZero` (no field: the runtime does not record the dividend), `StackOverflow { message }`. Any other panic the runtime raises as a string stays a string |
| Exited | 3 | the code passed to `baml.sys.exit`, as `i64` |
| Cancelled | 4 | nothing. Reported whenever the host cancelled the call, even if BAML code caught the cancellation and returned |
| TimedOut | 5 | nothing. The call's deadline (`timeout_ms`) passed. Like cancellation, it acts where the code waits (sleep, I/O, await); code that only computes runs on. If the host also cancelled the call, the first of the two decides the status |
| Refused | 6 | a UTF-8 message, not length-prefixed. The library did not run the call (bad arguments, an unknown function id, handle or target kind, too many calls in flight, a function that can wait on a platform that cannot switch tasks, an internal failure), or could not copy its result or thrown value (a cycle, more than 256 levels, a type object). In the last case the function did run |

## Limits and checks

- Every length is checked against the bytes left. Room reserved ahead of
  reading elements comes from one budget for the whole input (one element per
  input byte); a container that claims more grows as its elements arrive. A
  count of zero-byte values (`null[]`, a list of empty classes) is bounded by
  the input size plus 65,536.
- A value that contains itself (a cycle) cannot be copied and is refused. A
  value shared twice without a cycle is copied twice.
- Results are snapshots. A result shared with tasks the call left running may
  change while it is copied; the copy is memory-safe but may mix old and new
  contents.
