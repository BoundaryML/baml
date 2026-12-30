# bex2_boundary

A compiled BAML program as a shared library. `baml build --shared`
links the program with this crate's static library; any host language calls
it through the plain C functions declared in `baml_lib.h`. Data crosses as
bytes in both directions, in the format below; the host never touches BAML
memory. `hosts/python_ctypes.py` is a small hand-written host.

# The byte format

This is the contract between a compiled BAML library and its hosts. Host code
(hand-written or generated) encodes arguments and decodes results with it. The
library never trusts the bytes it receives: anything malformed ends the call
with status `Refused` and a message.

Format version: **5** (reported as `"format": 5` by `baml_lib_describe`). A host checks the number, and the interface digest, right after `baml_lib_init` and refuses a library whose format it was not built for: records, tags and event kinds it does not know can arrive. There is no binary compatibility between library versions yet: a host is built with the `baml_lib.h` of the library it loads (see "Versions" in `baml_lib.h`).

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
  exported signature names, also inside the function type of a whole parameter
  or result (a host function's parameters, a function value's result), with
  their qualified names. Two types can share
  a `name` (a program's own `HostCallable` next to `baml.errors.HostCallable`):
  hosts name classes and enums by `qualified_name`, which is unique.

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
| class `C` | each declared field, in declaration order, in its typed form (no names, no count). A generic class (`"type_params"` > 0 in `describe`) crosses here only under a type that gives its arguments (`{"kind": "class", "id", "args"}`: a derived function's `Box<int>`, or a field or element of such a type): each field in the typed form of its declared type with the arguments substituted and the result normalised as in Unions and optionals (a field `T?` with `T = int?` is `int?`, one presence byte; `T \| int` with `T = int` is `int`). See Generic functions and methods for how a host gets the field types. Host → library, an instance of a generic class without arguments (tag 10, which has no place for them) is refused: compiled code reads an instance's type arguments from the instance (a generic interface impl, `x is T`). Library → host, tag 10 of a generic class instance carries no type arguments: the type id, then the fields in the typed form of their declared types as `describe` lists them, where every position typed by a class parameter (a field `T`, the value of a field `T?`, the elements of a field `T[]`) is written self-describing (`describe` shows `erased` there); a host that needs the arguments takes them from the declared type where it has one. Such an instance (reached through `unknown`) cannot be sent back |
| opaque class (`"kind": "opaque"` in `describe`): a Rust-backed class (`rust class`: files, sockets, cancel tokens, hashers, response bodies), whose state cannot be copied. Any other class crosses by its fields, a field whose name starts with `_` included: a leading underscore means nothing to the bridge (BAML has no private fields yet) | `u64` handle (see Handles). Host to library: the handle must name an instance of that class |
| host value (`baml.host.Value`, written `root.host.Value` in BAML; `describe`: `{"kind": "host_value"}`) | tag `17`, then the `u64` token, in both directions (the same 9 bytes as the self-describing form; see Host values) |
| enum `E` | `u32` variant index (declaration order, as listed by `describe`) |
| `T?` | `u8` present (`0` or `1`), then `T` when present. An optional of a union, or a union with null anywhere in it, is laid out as in Unions and optionals: one presence byte for the whole value |
| `T[]` | `len` elements, then each element as `T` |
| `map<K, V>` | `len` entries, then for each entry `K` then `V` (insertion order). Host to library: a repeated key keeps its first position and takes the last value. Keys must be hashable (strings, ints, bools, floats, enums); anything else is refused |
| `(A, B, ...)` | each item in order (no count) |
| union `A \| B \| ...`, library → host | in its flat form (see Unions and optionals): `u32` member number (its position in the flat member list `describe` gives, which is in the canonical order: see Union member numbers), then the value as that member. The member is the one that is exactly the value's run-time type when there is one, else the first member, in the order the union is written at that place, that accepts the value. A list and a map keep, at run time, the element (key and value) types they were built under (a host's tag 16 member, the declared type of a BAML literal), so `[1, 2]` sent as `(int?)[]` under `int[] \| (int?)[]` comes back as that member; an instance names its class and an enum value its enum. A scalar keeps no type beyond its kind, so `string \| "a"` reports `"a"` as the `string` member, and `int \| 5` reports 5 as `int`. A union left with one member has no number |
| union, host → library | either the self-describing form (the library picks the member from the flat member list, see Union arguments), or tag `16`, one `u32` member number (its position in the flat member list `describe` gives), then the value in that member's typed form. A host that knows the member uses the second: it is never ambiguous, and the library still checks the value against the member. A union left with one member takes that member's own forms (no tag `16`) |
| `unknown`, interface | the self-describing form |
| erased (`"kind": "erased"`: a type parameter, a resource or prompt type) | host → library: refused, whatever the value. Compiled code still assumes the declared type there, which the library cannot know (a `Box<T>`'s field `value`, read as a `Person` by `Box<Person>` code). Library → host: the value's own type decides (the self-describing form), which is always safe to read; such values reach a host only through `unknown` |
| function, library → host | `u64` handle, issued under this position's declared type (the whole result, a field, an element, a member: see Handles) |
| function, host → library | `u8` kind, then `u64`: kind `0` = a handle the host got from the library (it must name a function issued under exactly this type, see Handles); kind `1` = a host function id (see Host functions). The same at any depth: a field, an element, an optional, a tuple item, a union member |
| future | `u64` handle (both directions, at any depth; issued under this position's declared type; host to library it must name a future issued under exactly this type) |
| `type` (`reflect.Type`; `describe`: `{"kind": "type"}`) | the type's description: `len`, then UTF-8 JSON (see Type values) |

`baml build --shared` exports the root package's functions and the methods of
its classes, generic ones included: a host calls a generic function through
`baml_lib_instantiate`, which gives a function with every type parameter
replaced (see Generic functions and methods), and an instantiated generic
class in a signature carries its type arguments, so the library builds an
instance of it with them. It leaves out, and lists with the reason in
`describe`'s `"not_exported"`:

- LLM functions and their synthetic helpers (the native runtime does not run
  LLM calls yet);
- `rust function` declarations that have no compiler-generated callable value wrapper (`CompiledFuncKey::RustValue`);
- functions that surely reach a builtin the native runtime does not
  implement (they would panic when called);
- methods of an `implements` block whose implementor is not a class with
  its own type parameters in order (`implements Robot for int`,
  `implements Robot for Crate<int>`): there is no host class to carry them.

An interface-typed or `unknown` parameter takes any value the library can
check at run time; it refuses an instance of a generic class sent there
without its type arguments (tag 10).

A recursive alias (`json`, `type DeepTree = int | DeepTree[]`) is not
erased: `describe` writes it unrolled once, with `unknown` at its
self-references, flat as in Unions and optionals, and the library checks a
value there against the alias at every depth.

The typed form depends on the direction in one place: a union inside it is a
member number plus the value from library to host, and a self-describing value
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
| 9 | tuple | `len`, then each item self-describing. A tuple of length 0 is the unit value, `null`; where the declared type has a list member it is the empty list instead, since a tuple also stands for a list. A recursive alias with a list member and no tuple member (`json`) refuses it, as it refuses every tuple |
| 10 | instance of a listed class | `u32` type id, then the fields in the **typed** form |
| 11 | value of a listed enum | `u32` type id, `u32` variant index |
| 12 | handle | `u64` handle, then `u8` kind: `0` function, `1` future, `2` object. Same layout both ways; the library ignores the kind it receives. Host → library, a function or future handle is accepted only where the self-describing value has a declared function or future type (a host function's result, an argument of a call through a function value, or inside those at a position the type reaches), checked as in the typed form; under `unknown` it carries no type to check and is refused (see Handles). Library → host, a function value or future at such a position is issued under its declared type. Instances of listed opaque classes use tag 10 instead (type id, then the handle) |
| 15 | host function | `u64` host function id. Host → library only: accepted where the self-describing value has a declared function type (a host function's result, an argument of a call through a function value), made under that type as in the typed form; refused under `unknown` (no declared function type) |
| 16 | union member | `u32` member number, its position in the flat member list `describe` gives (canonical order, see Union member numbers), then the value in that member's typed form. Both directions, and only where the declared type has two or more flat members. Host → library: in a typed argument, a host function's result or thrown value, an argument of a call through a function value (see the typed form and Host functions). Library → host: wherever the library writes a self-describing value whose declared type is such a union, naming the member that is the value's run-time type: a host call's arguments, the result and thrown value of a call through a function value, an exported function's thrown value, the positions the self-describing form reaches inside those (list and tuple items, map keys and values): only positions whose declared type a host can read in `describe`. Never inside an unlisted instance (tag 13): a host has no field types for a class `describe` does not list, so its fields are plain at any depth. A value no member takes (an error the runtime raises that the throws type does not name) is written as it is. Under `unknown`, or where the type is not a union, it is never written |
| 17 | host value | `u64` token (see Host values). Both directions |
| 18 | type | a `reflect.Type` value: `len`, then its description as UTF-8 JSON (see Type values). Both directions, also under `unknown` (a type carries its description) |
| 13 | instance of a class that is not listed | class name (`len`, UTF-8), `len` field count, then per field: name (`len`, UTF-8) and the value self-describing. Library → host only (thrown runtime errors, for example) |
| 14 | value of an enum that is not listed | enum name, variant name (each `len`, UTF-8). Library → host only |

Class names of tags 13 and 14 are qualified: `package.namespace.Name` for
library types (`baml.panics.UserPanic`) and `namespace.Name` for the program's
own types.

## Generic functions and methods

A generic function (`function first<T>(items: T[]) -> T`), a generic method,
or a method of a generic class is exported and listed in `describe` like any
function, with `"type_params"` (how many) and `"type_param_names"` (their
names, in order). For a method of a generic class the class's parameters come
first, then the method's own: `Stack<T>.peek` has one, `T`; a method `map<U>`
of `Stack<T>` has two, `T` then `U`. In its signature a type parameter shows
as `{"kind": "erased", "type_param": i}` where it is the whole type (and the
parameter or the function carries `"type_param": i` / `"returns_type_param":
i`), and anything that mentions one is marked `"generic": true`. Such a
function cannot be called as it is: its arguments have no type a host can
encode.

An associated type of a type parameter (`T.Item`) is the type it is pinned
to when the parameter's bound pins it: with `T extends Source<Item =
string>`, `T.Item` is `string` in `describe`, in every instance and on the
wire, as the generated SDKs type it. Where the bound does not pin it, it is
erased in the generic function and, in a derived function, the binding of
the type argument's `implements` block (`T = TextSource`, whose block says
`type Item = string`: `string`). A generic implementor's block is matched
against the type argument and its binding substituted (`Wrap<U>` with
`type Item = U[]`, given `Wrap<int>`: `int[]`), and a block for a narrower
pattern (`implements Bag for Fixed<int>`) applies to the types it matches.
When no block matches the type argument, or the interface has type
arguments, `baml_lib_instantiate` refuses the instantiation, naming the
associated type (`Bag.Item`) and the type.

A host calls it in two steps: it **instantiates** the function once with its
type arguments, which gives a **derived function**, then calls the derived
function like any other.

### `baml_lib_instantiate`

```c
int32_t baml_lib_instantiate(uint64_t func, const uint8_t *type_args, size_t type_args_len,
                             uint64_t *derived, uint8_t *out, size_t out_cap, size_t *out_len);
```

- `func`: the generic function's id from `describe`.
- `type_args`: UTF-8 JSON, an array with one type per type parameter, in
  order, each written exactly as `describe` writes types. Examples, for
  `first<T>`: `[{"kind": "int"}]`, `[{"kind": "string"}]`,
  `[{"kind": "class", "id": 3}]` (a listed class or enum by its type id, or
  by `"qualified_name"` instead of `"id"`), `[{"kind": "list", "of":
  {"kind": "int"}}]`, `[{"kind": "union", "members": [{"kind": "int"},
  {"kind": "string"}]}]`, `[{"kind": "optional", "of": ...}]`, `[{"kind":
  "map", "key": ..., "value": ...}]`, `[{"kind": "tuple", "items": [...]}]`,
  and an instantiated generic class: `{"kind": "class", "id": 5, "args":
  [{"kind": "string"}]}` (`Box<string>`). For a function with two type
  parameters, two types: `[{"kind": "int"}, {"kind": "string"}]`.
- Returns `BAML_LIB_OK` (0): `*derived` is the derived function's id and
  `out` holds its description, `*out_len` its length.
- `BAML_LIB_TOO_SMALL` (1): the description did not fit; `*derived` is set,
  `*out_len` is the length needed, nothing was copied. Call again with a
  bigger buffer (or `out = NULL`, `out_cap = 0` to ask the length first): the
  id is the same.
- `BAML_LIB_NOT_INSTANTIABLE` (9): refused; `*derived` is 0 and `out` holds a
  UTF-8 message naming what was wrong (truncated to `out_cap`; `*out_len` is
  its full length): not a generic function (or already a derived one), an
  unknown function id, the wrong number of type arguments (the message names
  the parameters), JSON that does not parse or is not an array, or a type
  argument the library cannot use (an unknown type, an erased type, a type
  the program has no run-time object for); the message names the argument by
  position and name.
- `BAML_LIB_ERR_NOT_INITIALIZED`, `BAML_LIB_ERR_INVALID_ARGUMENT` (a null
  `derived` or `out_len`, or a null pointer with a non-zero length) as
  elsewhere.

The description is one function entry in the form of `describe`'s
`"functions"` list, with every type parameter replaced by its argument:
`"id"` (the derived id), `"name"`, `"qualified_name"`, `"params"` (with
their substituted types), `"returns"`, `"throws"`, `"may_wait"`,
`"method_of"`, `"type_params": 0`, and two more fields: `"instance_of"`
(the generic function's id) and `"type_args"` (the type arguments, as the
library read them). A host binds its encoders and decoders to that entry
exactly as it does to an entry of `describe`.

The same generic function with the same type arguments gives the same
derived id every time, from any thread (type arguments that are written
differently but mean the same type, such as different spacing or a class by
name or by id, give the same id). Ids are positions after the last function
of `describe`, valid for this library until `baml_lib_shutdown`: after a new
`baml_lib_init`, instantiate again. **A derived id is never reused within a
process:** one obtained before a restart (`baml_lib_shutdown`, then
`baml_lib_init`) is refused as an unknown function, with a message saying
it was instantiated before a restart, and never names another function.
`baml_lib_stats` counts derived functions (`"derived_functions"`).

### Calling a derived function

A derived id is a function id like those of `describe`: `baml_lib_call` and
`baml_lib_call_sync` with target kind 0, with a deadline, cancel, host
functions, handles and function values, exactly as for any function. Its
arguments and result use the typed form of its substituted signature: for
`first<int>` the argument is a `list<int>` and the result an `int`; for
`first<int | string>` the elements are union members (self-describing or tag
16) and the result is in the member form. The library passes the type
arguments to the compiled code itself.

Two limits a typed host should know:

- **A union's flat member list depends on the instantiation.** Unions are
  flattened after substitution, so `T | int` with `T = int` is just `int`,
  and with `T = string | bool` it has three members. Member numbers (tag
  16, the member form of results) are the canonical order of the union
  after substitution, as the derived function's entry lists it: a host
  that generates code ahead of time computes them from the type arguments
  (Union member numbers).
- **A host substitutes a generic class's fields itself.** `describe` lists a
  generic class once, its fields typed with `{"kind": "erased",
  "type_param": i}` where they use a class parameter; a derived entry names
  an instantiated class as `{"kind": "class", "id", "args"}` and does not
  repeat its fields. To encode or decode such an instance in the typed form,
  a host replaces each `type_param: i` in the field types by `args[i]` and
  normalises the result exactly as a derived signature is normalised: an
  optional of an optional is one optional, null and nested unions flatten
  into one union, a union left with one member is that member. The library's
  decoder, encoder and scanner use that one substitution.
- **A static method of a generic class takes the class's parameters too**,
  even when its signature does not use them: `GenericBox<T>.new<V>` has two
  type parameters, `T` then `V`, and is instantiated with two types. Any type
  the library can realize does for a parameter the signature does not
  mention (`{"kind": "unknown"}`, for example).
- **An instance of a generic class cannot be sent self-describing.** Tag 10
  has no place for type arguments, so where a `Box<T>` crosses
  self-describing (under `unknown`, in a host call's arguments) the host
  cannot send one; in typed positions of a derived function (`Box<int>`) it
  crosses in the typed form as usual.

Type parameter bounds (`T extends Equals`) are checked at instantiation time
for every realizable interface bound carried in the manifest, and unsatisfied
bounds are refused with an error. Only bounds that the runtime cannot realize
remain unchecked at instantiation and fail if compiled code relies on them.

Methods of the project's classes are exported as `Class.method`, where
`Class` is the class's qualified name in `describe` (`namespace.Class.method`
for a class in a namespace), so two classes of one name in two namespaces
give their methods distinct names; `method_of` holds the class's type id.
A free function in a namespace named like a class (`alpha.Greeter.who` in
namespace `alpha.Greeter`) can still have the same `name` as a method of
that class: a host keys functions by `id`, and resolves a method by
`method_of` and its method name, never by `name` alone. (The library calls
by id only; nothing in it resolves names.)
An instance method's first parameter is `self`, sent in its typed form (a
handle for an opaque class).

The methods of a class's `implements` blocks are exported too, each as its
own function named `<Class as Interface>.method` with `describe`'s
qualified names, the class's type parameters and the interface's arguments
(`<Dog as Animal>.speak`, `<Num as Into<string>>.into`, `<Crate<T> as
Into<T>>.into`, `<baml.net.TcpStream as baml.io.Read>.read`). Names stay
unique: a class's own `speak` is `Dog.speak`, its `Animal` one `<Dog as
Animal>.speak`, and two interfaces giving `speak` give two names. No host
parses the name: such an entry also carries `"class"` (the type id, as
`method_of`), `"method"` (the method's name), `"interface"` (the interface
as `describe` writes a type, with `"args"`, its type arguments) and
`"default": true` when the body is the interface's default method. A
default method is exported once per class that does not write its own; its
`self` is that class. A generic implementor's methods take the class's type
parameters and are instantiated like any method of a generic class. Which
of these BAML calls without `upcast` (`dog.speak()`) is the SDK's to work
out from these fields.

## Handles

Values that cannot be copied cross as handles: function values, futures, and
instances of opaque classes. A handle is a number (`u64`, never 0), not a
pointer. It keeps its object alive and names the same object every time it is
passed back, including across garbage collections.

**One object, one id.** While the host holds a handle to an object, every
crossing of that object to the host (a result, a thrown value, the
arguments of a host call, at any depth) carries the same id, so two host
references to one object can be compared by id. The library counts: one
more for every time it writes the id into bytes the host receives (an
object twice in one result counts two). The host gives one count back per
reference it received, with `baml_lib_release`; when the last count goes,
the handle is forgotten, and a later crossing of the object gets a new id.
Passing a handle back to the library (arguments, a reply, a call target)
does not change its count. Bytes that never reach the host, or that the
host never reads (a result refused or dropped, a reply refused, shutdown),
give their counts back as they always released their handles. `stats`
reports `"handles"` (distinct live ids) and `"handle_counts"` (their counts
together).

Function values and futures carry no type at run time, so the library
checks them against the type it issued them under. **Issued:** a function
value or future the library writes in a typed position (the whole result, a
class field, a list or map element, an optional, a tuple item, a union
member, at any depth, a field of a tag 10 instance included) is issued under
that position's declared type (with a generic class's type arguments
substituted), which `describe` gives in full: `params`, `returns`, `throws`
and `exact` for a whole parameter or result, the same under `signature`
anywhere else. So a `Scaler { factor: int, scale: (x: int) -> int }` a call
returned gives the host a `scale` it can call (see Calls through a function
value). **Accepted:** a handle for one is accepted in a typed position, at
any depth, whose declared type is the same type as the one it was issued
under, so that `Scaler` goes back to `apply(s: Scaler, x: int)` with its
field present. Parameter names do not count; the throws type does, because
compiled code reads a caught value as the declared throws type (a catch-all
arm does not check it). A position whose function type declares no throws
(written without a `throws` clause, so `unknown` at run time: `describe`
says `"throws": {"kind": "unknown"}`) takes a function value of any throws
type, since compiled code checks such a caught value before using it.
The same holds where a value is self-describing but its position has a
declared type that reaches the function value: a host call's arguments
(the host function's parameter types), a host function's result and a call
through a function value's arguments and result (its function type), at
the positions those types reach (list and tuple items, map values,
optionals, a member of a union written with tag 16). So a host callback
handed a BAML closure can call it, and a host function returned by a host
function is a function BAML can call. **Under `unknown`** (where no such
type reaches: an `unknown` parameter or result, the elements of an unlisted
instance, a union member written without tag 16) a function value or future
carries no type: it is issued without one and can only be released, and
sent back there it is refused ("under `unknown` it carries no type"). One object keeps one id wherever it crosses:
a handle first issued without a type gains one when the same object later
crosses in a typed position, and keeps the first type it was issued under
after that.

**Handles in accepted bytes.** A handle named in bytes the library accepted
(a call that got a call id, a reply that got OK) stays valid until the
library has read those bytes or dropped them, whatever the host does to it
meanwhile. The host may release such a handle as soon as the call that
handed over the bytes has returned. The library reads an async call's
arguments on a worker after `baml_lib_call` returned, and a host reply when
the waiting task resumes, possibly long after the reply function returned
OK: so when it accepts such bytes it pins every handle in them (found by
the same read-only walk that finds host value tokens), and a release of a
pinned handle takes effect when the last pin goes, once the bytes were
decoded (the decoded values then keep the objects alive) or dropped
(cancelled before decoding, a reply nobody reads, refused bytes). The id
itself is released at once: anything that names it after the release (new
argument bytes, a new reply, a new target, through the sync or the async
functions) is refused as an unknown or released handle, the same as a freed
one; only bytes accepted before the release still resolve it. Calls whose declared
types cannot hold a handle (no opaque class, function, future, `unknown` or
interface in them) are not scanned, and `baml_lib_call_sync` arguments are
read before it returns, so they need no pins.

After a call function returns a call id, the host may release every handle
that call named, its target included. The function value handle of a call
with target kind `1` is pinned the same way until the library has resolved
the target (and read the receiver of a bound method), for
`baml_lib_call_sync` too, where another thread may release it while the call
runs. A handle already released when the call is submitted is refused, even
while bytes accepted earlier still pin it; only a release after acceptance
no longer fails the call. Method
calls on a handle receiver name it in the argument bytes (`self`, the first
parameter), so the bytes rule above covers them; no other call form names a
handle outside its bytes.

`baml_lib_release(handle)` gives back one count of a handle and forgets it
with the last one. A released or unknown handle is
refused wherever a host names it after the release (status Refused for a
call, a contract violation for a reply, `BAML_LIB_UNKNOWN_HANDLE` from
`release`; bytes accepted before the release still read it, see above); ids
are never reused for another object: an id carries a tag of its library
(which loaded copy, and which successful init of it), a counter that changes
each time its slot is freed (at the release of its last count, or when the last pin of a
pinned slot goes; a slot is retired before its counter wraps), and the slot
index, so an id from another
library, or from before a shutdown and init, names nothing. One init has
2^24 - 1 slots, and a retired slot is not used again, so it issues at most
about 2^24 x 65,535 handles (and at most 2^24 - 1 live at once); past that,
values that cross as handles are refused until shutdown and init. Handles a host never
releases live until `baml_lib_shutdown`. If the library fails to copy a result
after creating handles for parts of it, it releases them again.

## Calls through a function value

`baml_lib_call` / `baml_lib_call_sync` with target kind `1` and a handle that
names a function value. The argument bytes are a `u32` count, then that many
self-describing values (no presence bytes); the count must equal the
function's number of parameters, and each value is checked (and converted, as
for union arguments) against the declared parameter type. So only a function
value whose declared type is exact can be called: one issued under a
declared type (see Handles) whose function type has no type parameter or
erased type in it (`"exact": true` in `describe`). A function type or a
future in its signature is fine: such an argument or result crosses as a
handle (or a host function) checked against that type. The result (status
Returned) is one self-describing value.

## Call options

A call can carry options in front of its argument bytes. The host ORs
`BAML_LIB_TARGET_OPTIONS` (`0x100`) into the target kind of `baml_lib_call`
or `baml_lib_call_sync` (`0x100` for a function id, `0x101` for a function
value), and the argument bytes then start with an **options block**:

- `u32` option bits;
- for each bit that is set, in bit order, that option's payload;
- then the usual argument bytes of the target.

A library refuses a call (status Refused, a message naming the bit) whose
block sets a bit it does not know; it never skips one. `describe` says what a
library supports in a top-level `"capabilities"` list: `"call_options"`
means this block with the options below, `"instantiate"` means
`baml_lib_instantiate` (see Generic functions and methods). A host that does
not use them ignores the key; one that does checks it when it
loads the library.

### Bit 0: cancel tokens

Payload: `u32` count, then that many `u64` handles of
`baml.spawn.CancelToken` objects. Every library exports
`baml.spawn.CancelToken.new`, `.any`, `.cancel` and `.is_cancelled` (unless
it was packed with `BAML_BOUNDARY_EXPORT_PACKAGES=none`), so a host makes a
token with `new`, combines tokens with `any(tokens)` (a token that fires when
any of them fires), fires one with `cancel(self)` and reads it with
`is_cancelled(self)`, like any exported function; a token crosses as a handle
(an opaque class).

The behaviour is today's back ends' (`_baml={"cancel": token}` in Python,
`cancel` in the call options of the other SDKs):

- the call is cancelled when **any** of its tokens fires, from any thread:
  the host calling `cancel`, BAML code calling `t.cancel()` on the same token
  (passed to it as an argument, for example), or a composite token made with
  `any` whose source fires;
- **one direction only**: cancelling the call (`baml_lib_cancel`, its
  deadline) never fires its tokens, and a token shared by several calls
  stays usable for the others;
- a token that has **already fired** makes the call end Cancelled before it
  runs, even one that never waits;
- the status is the one `baml_lib_cancel` gives: Cancelled where the code
  waits; a call that computes to its end without waiting again returns its
  result (README, Results);
- `baml_lib_call_sync` takes tokens too: a thread blocked in it returns
  Cancelled when another thread (or BAML code) fires a token.

The handles follow the rules of any handles in accepted bytes (Handles): a
call that got a call id keeps them valid until it has read them, so the host
may release a token handle once the call function returned; a handle that is
unknown, released or pending release when the call is submitted is refused
(status Refused, the message names the handle), and so is a handle that is
not a `baml.spawn.CancelToken`. The block itself holds no host values or
host functions.

Example: `echo_int(7)` with one token, handle `0x0001000000000003`, through
`baml_lib_call(0x100, id, bytes, len, 0)`:

```
01000000                  option bits: bit 0
01000000                  one cancel token
0300000000000100          its handle
01 0700000000000000       the arguments: present, i64(7)
```

## Host functions

A function-typed position can take a host function: in an exported
function's arguments, kind `1`, then a `u64` id the host chose, as a whole
parameter or at any depth (a field of a class the host builds, a list
element, an optional, a member); in a host function's result and in the
arguments of a call through a function value, tag 15 and the id, where
the declared type there is a function type (so a host factory can return a
host function that BAML then calls). The library makes it a BAML closure.
It is accepted only where the declared function type is exact (no type
parameter or erased type in it; function types and futures in it are
checked as handles), because every answer is checked against it, and not
under `unknown`.

When BAML code calls it, the host gets a host call for the call that is
running the code (the call whose task, or a task it spawned, calls the host
function, whichever call created it). While that call is a
`baml_lib_call_sync` whose result has not been returned yet,
`baml_lib_call_sync` (or `baml_lib_reply_sync`) returns
`BAML_LIB_HOST_CALL`; otherwise it is an event of kind `HOST_CALL` carrying
that call's id, which can name a call that has already returned (tasks
outlive the call that started them). Its bytes are a `u32` count, then the
arguments, self-describing; it carries the host function id and a reply id.

The host answers an event with `baml_lib_host_reply` and a host call that
`baml_lib_call_sync` or `baml_lib_reply_sync` returned with
`baml_lib_reply_sync`, from any thread (the thread that calls
`baml_lib_reply_sync` then waits for the call); the other function refuses
it with `BAML_LIB_WRONG_REPLY` and delivers nothing. The answer is status
`0` with the result, or `1` with a value BAML code receives as thrown, one
self-describing value either way, or `2`, a host error (see Host errors),
or `3`, a **panic**: one self-describing value, exactly what the library
hands a host as a panic value: a string, an instance (tag 10) of a
`baml.panics` class that `describe` lists, or a runtime panic in the tag 13
form the library reports it in (see Results: `baml.panics.DivisionByZero`
with no field, `baml.panics.StackOverflow` with `message`; a tag 13 form
with any other class or fields is refused), raised as the runtime raised it.
So a host passes on a panic it got from a nested call by sending its bytes
back unchanged, and the outer call ends Panicked with the same value. The library
raises a panic in the waiting task marked as one, so ordinary catch arms
skip it and `catch_all_panics` catches it, like any runtime panic; uncaught,
it ends the call Panicked with that value, whatever the throws type
(`baml.panics.Exit { code }` ends it Exited with that code, as
`baml.sys.exit` does, and as today's back end does when a callback lets an
exit through). A host
uses it to pass on a panic from a nested call into BAML (a `DivisionByZero`
it got back), or to report a result it cannot encode (an instance of
`baml.panics.HostContractViolation` it builds itself).
A result or thrown value is read against the declared type, as an argument
of a call through a function value is: wherever that type is a union with
two or more flat members, at any depth the self-describing form reaches
(the value itself, list and tuple items, map keys and values; class fields
are typed already), the host may name the member with tag 16, as in a typed
argument. Under `unknown`, or where the type is not a union, tag 16 is
refused. Example: for `f: (int) -> string | int` (canonical flat members `int`,
`string`), the reply status `0` with bytes `10 00000000 0700000000000000` is
tag 16, member 0 (`int`), `i64(7)`; `07 00000000` (an empty list) under
`string[] | int[]` (canonical flat members `int[]`, `string[]`) is ambiguous,
`10 00000000 00000000` names `int[]`.
The result is checked against the function type's result type and a thrown
value against its throws type; a function type that declares `throws never`
takes no throw, and one that declares no throws takes any thrown value as
`unknown`. A host error is allowed where the throws type accepts
`baml.errors.HostCallable`.

An answer that does not fit, a panic that is neither a string nor a listed
`baml.panics` instance, a status other than `0` to `3`, or bytes
that do not parse, are a **contract violation**. They are never given to BAML
code: the call running the host function ends, as a cancel ends it (a task
waiting elsewhere in it gets Cancelled), with status **Panicked** and an
instance of `baml.panics.HostContractViolation { message: string,
class_name: string?, language: string? }` (self-describing: tag 10, the
class is listed whenever host functions can be passed). `message` names the
host function and what was wrong; `class_name` and `language` are those of a
host error the throws type refused, else null. (A library built without the
class reports status Refused and the message instead.) BAML code sees that
cancellation where it called the host function; `catch_all_panics` catches
it (no other catch does), but the call still ends with the violation, no
value from the host reaches BAML code, and the call's tasks make no further
host calls. When the library itself cannot make the host call (it cannot copy
an argument, for example), the call ends Refused the same way.

The BAML task waits for the answer; cancelling the call (or its deadline)
ends the wait with Cancelled (or TimedOut), and a late `baml_lib_host_reply`
is refused with `BAML_LIB_UNKNOWN_REPLY`. For a `baml_lib_call_sync`, the
late `baml_lib_reply_sync` returns how the call ended (TimedOut, ...), and
nothing of the call is left after it. When the collector frees the closure,
the host gets `HOST_FN_DROPPED` with the id and the id of the call that
created it, and may forget the function once it has answered the host calls
to it that it holds (one handed over earlier can still be waiting). Host
function ids follow the counting rule of host value tokens (see Host
values): every id in bytes the library accepted gets exactly one
`HOST_FN_DROPPED`, also when the library made no closure for it (the call
was cancelled, timed out or refused before its arguments were decoded, or
refused them, or a reply carried one), and it comes after every host call
that names the id. Host functions need task
switching: aarch64 and x86-64 System V have it; elsewhere a call that passes
one is refused.

## Type values

A `reflect.Type` value crosses **by description**, not as a handle: the
JSON form `describe` writes types in, which is also what
`baml_lib_instantiate` reads for a type argument. Typed, it is `len` and the
UTF-8 JSON; self-describing, tag 18 and the same. There is nothing to
release and no identity to keep: two `reflect.Type` values are equal in BAML
exactly when their types are (structurally), so a description is the whole
value.

- **Library → host**: the reflected type as `describe` would write it
  (`{"kind": "int"}`, `{"kind": "list", "of": ...}`, `{"kind": "class",
  "id": N, "name": "..."}` with `"args"` for a generic class, `{"kind":
  "literal", ...}`, `{"kind": "type"}` for `reflect.Type` itself), with one
  difference: a recursive alias is named, `{"kind": "alias",
  "qualified_name": "..."}`, instead of unrolled, so it comes back as the
  alias (a non-recursive alias is already expanded by the compiler). A type
  that a description cannot say is refused with the reason: a class, enum,
  interface or recursive alias that `describe` does not list, an interface
  type with type arguments or associated types, a type variable, a
  projection, a media type.
- **Host → library**: any description `baml_lib_instantiate` takes: classes
  and enums by `"id"` or `"qualified_name"`, a recursive alias by
  `"qualified_name"`, function types with `params` / `returns` / `throws`
  (also nested under `"signature"`). The library makes the type object;
  a description that is not JSON, names nothing listed, or has a type
  parameter or erased part in it is refused.

## Host values

A host value is a value the host owns: BAML code holds it and passes it on,
but cannot build one or look into it (`baml.host.Value`, written
`root.host.Value` in BAML; `describe`: `{"kind": "host_value"}`). On the wire
it is a `u64` token the host chooses; the library never interprets it.

- Host → library: wherever the declared type is `baml.host.Value`, and
  inside `unknown` (and union members that name it), tag `17` then the token.
  The library builds one `baml.host.Value` object holding the token. Within
  one call, a token that arrives again (another argument, a list item, a
  field, a map key or value, a host function's reply to that call) is the
  same object, so `==`, hashing and map keys agree in BAML; the object is
  kept for the call until it ends. Across calls the same token is a new
  object each time, because the heap has no weak reference an embedder can
  use to find a still-living object without keeping it alive.
- Library → host: a `baml.host.Value` object crossing out (a result, a field,
  an element, inside `unknown`, a thrown value, a host call's argument) is
  tag `17` then its token. No handle is issued: the host already owns it.
- When the collector frees that object, the host gets one event
  `HOST_VALUE_DROPPED`: `host_fn` holds the token, `call` the call whose
  arguments or host reply brought it in. A repeat of a token within a call
  (which made no object of its own) gets its event when the decode of those
  bytes ends, so the count below holds unchanged.

Counting rule (the same for host function ids and `HOST_FN_DROPPED`, see
Host functions): every token in bytes the library accepted (a call that got
a call id, a reply that got OK) gets exactly one dropped event, whatever
then happened to those bytes; the dropped event for a token is the last
event that names it. The only exception is malformed bytes: tokens after
the point where parsing failed are not reported. Bytes whose layout the
library cannot know count as malformed from their first byte: the
arguments of a call to an unknown function id or target kind, and a reply
with an unknown status.

So a host keeps a count per token: one up per send, one down per event, and
forgets the token (frees its object) at zero. A token crossing back out
changes nothing. The same token sent twice is two sends and two events.
"Whatever then happened" covers everything after acceptance: arguments the
call decoded and kept, arguments it refused for their type (every token in
them, also after the refused value), arguments never decoded because the
call was refused (too many calls in flight, shutting down), cancelled or
timed out before it started, and a reply dropped because its task stopped
waiting (a cancel or deadline racing the reply, a `baml_lib_reply_sync`
after the deadline) or refused as a contract violation. The library makes
the token's object, or, when it does not, finds the token in the bytes
without building anything and reports it.

"The last event that names it": an event, a `call_sync` / `reply_sync`
result or a result kept for `baml_lib_take` that carries a token holds back
that token's dropped event until the host has it (the event is popped, the
result is returned or taken). A failure nobody awaited (`UNHANDLED`) holds
back the dropped events of the tokens in it until it is posted. So a host
never sees a token after it freed the token's object.

`baml_lib_shutdown` is outside the rule: a host forgets every token at
shutdown, and objects still alive then send no event.

## Host errors

A host function can answer a host call with a third kind of reply next to
"returned" (`0`) and "threw" (`1`): **host error** (`2`), an exception of the
host's own. Its bytes are an instance of `baml.errors.HostCallable` in the
typed form, its five fields in order:

| Field | Bytes |
|---|---|
| `message` | `len`, UTF-8 |
| `class_name` | `len`, UTF-8 (the host exception's class) |
| `language` | `len`, UTF-8 (`"python"`, `"typescript"`, ...) |
| `traceback` | `u8` present (`0` or `1`), then `len`, UTF-8 when present |
| `_handle` | tag `17`, then the token of a host value holding the original exception |

The library builds the `HostCallable` instance itself and throws it into the
waiting task, where BAML code catches it like any error (`e.class_name`). It
is allowed where the function type's declared throws type accepts
`HostCallable`: that class, a union that has it, or no declared throws at all
(`unknown` at run time). Anywhere else (`throws never`, another class) it is
a contract violation (see Host functions).

`baml.errors.HostCallable` crosses by its fields, like any class that is
not Rust-backed. `describe` lists it as a class with its five fields, and an
instance crossing to the host (thrown out of the
call, returned, a field, inside `unknown`) is written as an ordinary instance
(tag 10 when listed), `_handle` as tag `17` with the token, so the host can
give its caller the original exception back. A host can also send one with
tag 10. `baml build --shared` keeps `baml.errors.HostCallable`,
`baml.host.Value` and every `baml.panics` class (`HostContractViolation`
among them) in the library, and lists them in `describe` with their fields,
whenever an exported signature has a function type, `unknown` or
`baml.host.Value` in it.

## Failures nobody awaited

A task that a call spawned and that ended with an error nobody awaited is
reported as an `UNHANDLED` event once a subsequent garbage collection observes
that the task's future became unreachable without being awaited (not during
`baml_lib_shutdown`): the call's id, status Threw or Panicked with the error
self-describing, status Exited with the exit code as 8 little-endian bytes
(`i64`), or status Refused with a message when the error cannot be copied
without a handle. The library knows nobody awaited it only
when the collector finds the task's future unreachable, so the event comes
after a collection, possibly long after the call returned. An awaited failure
never produces one. Tasks still referenced at shutdown are not reported.

## Unions and optionals

Every union crosses flat, the same way in `describe`, results and
arguments, whatever nesting and aliases the source used:

1. Collect the members depth first, in declaration order. A member that is
   a union contributes its members; a member that is optional contributes
   `null` and then its inner type (its members, when that is a union).
   Aliases are looked through, recursive ones (`json`) too: `json?`, and
   `T?` or a generic class's field `T?` with `T = json`, are `json`'s own
   flat type, and `DeepTree?` (`type DeepTree = int | DeepTree[]`) is
   `optional(union[int, list(unknown)])`. Only the alias's self-references
   stay as they are (`unknown`).
2. Take `null` out, and remove duplicates, keeping the first occurrence.
3. If `null` was anywhere, the type is `optional` of what is left: one
   presence byte for the whole value (`00` absent, `01` present), then the
   rest. There is never a second presence byte or a second member number
   inside.
4. What is left is a union of two or more members, or one member, which is
   just that type (no number, no union in `describe`). A type left with no
   member at all is `null`.
5. The members of a union of two or more are **numbered in the canonical
   order** (Union member numbers, below), which depends only on the member
   types: `describe` lists them in that order (`{"kind": "union",
   "members": [...]}`), so a member's number is its position there. Library
   → host writes one `u32` member number, then the member's typed form;
   host → library sends the self-describing form and the library picks the
   member, or tag `16`, one `u32` member number and the member's typed form.

**Only the numbers are canonical.** Which member a value is matched to
when it fits more than one (the library picking the member of an
untagged, self-describing argument, and the member of a result) follows
the order written at that place, as in step 1. So `string | bool` and
`bool | string` describe and number their members alike (`bool` 0,
`string` 1), and each still matches a value that fits both members by its
own written order.

So `(int | string)? | bool`, `(int | string | bool)?` and
`int | string | bool | null` are one type, `optional(union[bool, int,
string])`.

### Union member numbers

The canonical order compares two member types as `describe` writes them
(a recursive alias as its body, its self-reference `unknown`), first by
kind, in this order:

`null`, `bool`, `int`, `float`, `string`, `bytes`, `bigint`, `literal`,
`enum`, `class`, `interface`, `host_value`, `list`, `map`, `tuple`,
`optional`, `union`, `function`, `future`, `unknown`, `never`, `type`,
`erased`.

Two types of the same kind compare by their parts:

- `literal`: first the literal's sort, in the order bool, int, float,
  string, bigint (`"bigint": true`); then the value: `false` before
  `true`, ints and bigints by numeric value, floats by numeric value,
  strings by their UTF-8 bytes.
- `enum`: the qualified name (by UTF-8 bytes, as everywhere below); the
  whole enum before any of its variants (`"variant"`), variants by index.
- `class`: the qualified name, then the type arguments (`"args"`, absent
  is none): first their number, then one by one.
- `interface`: the qualified name.
- `list` and `optional`: the inner type (`"of"`).
- `map`: the key, then the value.
- `tuple`: the number of items, then the items one by one.
- `union` (inside a member): the number of members, then the members one
  by one, each union taken in its own canonical order.
- `function`: the number of parameters, the parameters one by one, then
  the result, then the thrown type.
- `future`: the value, then the thrown type.
- `erased`: one without `"type_param"` before one with it, then by
  `"type_param"`.
- Every other kind has no parts: two types of it are equal.

A qualified name is the one in the type's entry in `describe`'s `"types"`
list. Two different members of one flat union never compare equal.
`tests/fixtures/union_order.json` lists unions with their members in this
order; a generator that computes the order itself runs the same cases.
For a derived function (`baml_lib_instantiate`) the order is that of the
union after substitution.

Worked examples. `i64(7)` is the 8 bytes of 7, `u32(n)` the 4 bytes of n,
`str("a")` is `u32(1) 61`. An argument starts with its presence byte `01`
(Arguments), not shown here.

| Type (`describe`) | Value | Host → library | Library → host |
|---|---|---|---|
| `(int \| string)?` (`optional(union[int, string])`) | `7` | `01 02 i64(7)`, or `01 10 u32(0) i64(7)` (member form) | `01 u32(0) i64(7)` |
| | `"a"` | `01 04 str("a")` | `01 u32(1) str("a")` |
| | `null` | `00` | `00` |
| `(int \| string)? \| bool`, or an alias of it (`optional(union[bool, int, string])`) | `7` | `01 02 i64(7)` | `01 u32(1) i64(7)` |
| | `"a"` | `01 04 str("a")` | `01 u32(2) str("a")` |
| | `true` | `01 01 01`, or `01 10 u32(0) 01` (member form: one number into the flat list) | `01 u32(0) 01` |
| | `null` | `00` | `00` |
| class field `v: (int \| string)? \| bool` | `v = 7` | the field's bytes: `01 02 i64(7)` | `01 u32(1) i64(7)` |
| list `((int \| string)? \| bool)[]` | `[7, "a", true, null]` | `u32(4) 01 02 i64(7) 01 04 str("a") 01 01 01 00` | `u32(4) 01 u32(1) i64(7) 01 u32(2) str("a") 01 u32(0) 01 00` |
| `(int \| bool)? \| bool` (`optional(union[bool, int])`: `bool` once) | `true` | `01 01 01` | `01 u32(0) 01` |
| `type A1 = int \| bool`, then `A1 \| bool` (`union[bool, int]`: no null) | `7` | `02 i64(7)` | `u32(1) i64(7)` |
| | `true` | `01 01` | `u32(0) 01` |
| `((bool \| null) \| int) \| bool` (`optional(union[bool, int])`) | `true` | `01 01 01` | `01 u32(0) 01` |
| | `7` | `01 02 i64(7)` | `01 u32(1) i64(7)` |
| | `null` | `00` | `00` |
| `string[] \| int[]` (`union[list(int), list(string)]`) | `[]` | self-describing `07 u32(0)` is ambiguous and refused; `10 u32(0) u32(0)` names `int[]` | `u32(1) u32(0)` for a list BAML built as a `string[]` or with no element type; `u32(0) u32(0)` for one built as an `int[]` (the member that is its run-time type) |

A thrown value is always self-describing. Under a declared throws type that
is a union of two or more flat members it is written in the member form:
`7` thrown from a function that `throws (int | string)? | bool` is
`10 u32(1) i64(7)`; under `throws unknown` (or none declared) it is
`02 i64(7)`.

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
library picks the member of the flat member list (see Unions and optionals),
considering the members in the order the union is written at that place,
with the rule of today's SDK:

1. Rank each member by how the value's shape stands to it: *identity* (the
   value's own type: an `int` under `int` or a matching literal, `null` or the
   empty tuple under `null`, a tag 10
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
   wins (`[1, 2]` under `int[] | float[]` is an `int[]`). A list (tag 7) is
   naturally a list and a tuple (tag 9) a tuple: under `int[] | (int, int)`,
   in either order, `[7, 2]` is the `int[]` and `(7, 2)` the tuple, as in
   today's Python SDK. (Today's JavaScript SDK lets a tuple member take an
   array first, since JavaScript has no tuples; a host that means the tuple
   sends tag 9 or names the member with tag 16.) Then the member that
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
| Panicked | 2 | the panic value, self-describing: an instance of a `baml.panics` class (tag 10 when listed, else tag 13). A host reply the library could not accept is `baml.panics.HostContractViolation` (see Host functions). The runtime raises division by zero and stack overflow as message strings marked as panics; the library reports them as tag 13 instances of their class: `DivisionByZero` (no field: the runtime does not record the dividend), `StackOverflow { message }`. Only a value the runtime marked is read this way: a string user code throws is Threw, whatever it says. An index out of bounds and a missing map key are raised as plain strings, which compiled code's catch-all arms catch (the interpreter raises panic classes there), so they arrive as Threw strings (for example `IndexOutOfBounds: index 7 out of range for length 3`). Any other panic the runtime raises as a string stays a string |
| Exited | 3 | the code passed to `baml.sys.exit`, as `i64` |
| Cancelled | 4 | nothing. The host's cancel ended the call: before it started, or where its code waited (sleep, I/O, an await, a host call) |
| TimedOut | 5 | nothing. The call's deadline (`timeout_ms`) passed and ended the call where its code waited. Like cancellation, it acts where the code waits (sleep, I/O, await); code that only computes runs on. If the host also cancelled the call, the first of the two decides the status |
| Refused | 6 | a UTF-8 message, not length-prefixed. The library did not run the call (bad arguments, an unknown function id, handle or target kind, too many calls in flight, a function that can wait on a platform that cannot switch tasks, an internal failure), or could not copy its result or thrown value (a cycle, more than 256 levels, a type object). In the last case the function did run |

The status says what ended the call. A call whose code ran to its end
reports Returned or Threw (or Panicked, Exited) with its value, whatever
cancel or deadline fired meanwhile: a call that only computes past its
deadline, or after `baml_lib_cancel`, returns its result, as today's back
end does; so does one whose code caught the cancellation
(`catch_all_panics`) and went on. Cancelled and TimedOut mean the
cancellation that the cancel or the deadline raised where the code waited
ended the call. A host reply the library could not accept is the exception:
the call ends with the contract violation (see Host functions) however its
code went on.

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
