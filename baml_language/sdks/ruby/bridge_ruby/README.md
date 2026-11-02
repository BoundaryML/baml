# BAML Ruby/Sorbet runtime

The Ruby runtime runs generated BAML Ruby/Sorbet SDKs. It contains pure Ruby code and the committed protobuf clients, and depends on `ffi`, `google-protobuf` and `sorbet-runtime`. Ruby 3.2 or newer is required.

Add the Ruby bridge once, then run `baml bridge build` whenever your BAML changes.

```sh
baml bridge add --name ruby --language ruby/sorbet --destination ./generated
baml bridge build
```

The first command adds this section to `baml.toml`.

```toml
[bridge.ruby]
language = "ruby/sorbet"
destination = "./generated"
naming_convention = "language"
```

The SDK embeds the program and runtime metadata. Add `generated/baml_sdk/` to your application's load path to load `baml_sdk.rb`.

```ruby
require "baml_sdk"

puts BamlSdk.hello_world
call = BamlSdk.hello_world_async
puts call.wait
```

Generated functions initialize the runtime on their first call. `BamlSdk.initialize!` initializes it eagerly. The process can load only one generated BAML program; a forked child must exec before using an inherited runtime.

## Sorbet types

`rbi/baml.rbi` is the runtime contract used to check generated code. Check
it alongside your generated `baml_sdk.rb` and `baml_sdk/` sources.

Generated structs compare by their fields and bound generic type arguments.
Function types accept either a typed Proc or a `Baml::Closure` returned by BAML.

## Generic values and calls

Generated generic classes use Sorbet's normal `type_member` and `[]`. The engine
infers generic function arguments from values where possible. To bind them
explicitly, pass named tokens, for example `identity(5, _types: { T: Integer })`.
Tokens include `Integer`, `String`, `Float`, `T::Boolean`, `NilClass`, generated
classes and enums, and `Baml::Types.list(t)`, `.map(k, v)`, `.optional(t)` and
`.generic(Klass, *args)` for compound types. Sorbet's erased `Klass[T]` is not a
runtime token for a parameterized class; use `Baml::Types.generic(Klass, T)`.

For a host-built instance that must retain concrete runtime arguments, use:

```ruby
box = Baml.bind_types(BamlSdk::GenericTests::GenericBox[Integer].new(value: 5), Integer)
box.pair_with("hello", _types: { U: String })
```

`bind_types` returns the same instance and preserves its Sorbet type. Decoded
instances retain their runtime arguments automatically. `Baml::Types.instance_args`
returns these bindings in canonical form, with optionals and unions flattened.
`T::Struct#with` creates a new instance and drops this binding, so bind the copy again when needed.
Explicit method bindings require a bound receiver; bare calls can infer from
an unbound receiver's fields.

## Native library lookup

Set `BAML_BRIDGE_PATH` to the absolute filename of a native bridge library built for the runtime's canonical BAML toolchain version. The loader checks the bridge ABI and canonical toolchain version before use.

## Build locally

The committed `google-protobuf` clients under `lib/baml_bridge/cffi/v1/` come from the authoritative CFFI V1 schemas. Regenerate them from `baml_language/` with:

```sh
cargo build -p bridge_ctypes
```

A clean regeneration must leave these clients unchanged.
