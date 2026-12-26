---
date: 2026-10-18
repository: baml4
---
# State of BAML↔Ruby completeness

The Ruby/Sorbet SDK generates typed functions, classes and enums for user code and supported standard-library symbols. It runs sync and async calls through the V1 C bridge, with call controls, generics, host callbacks, callable BAML closures, media and host-driven streaming. The tables below separate tested support from remaining gaps.

✅ means a named Ruby test proves the stated support, 🚧 means only part of the row is tested or supported, and ❌ means unsupported or not yet parity-verified. The Python column is copied from `ref-python-state-of-completeness.md` at commit `b74b83a3ab`, including its qualifications; it is not a claim about today's Python SDK. Links to `customizable/test_*.rb` identify real-engine tests; streaming tests use the keyless replay server. Fake-bridge tests are identified separately.

Validation: `cargo nextest run -p sdk_test_ruby_sorbet` passes all 17 harness tests, including minitest and Sorbet checks for all five shared fixtures, the fixture manifest, runtime and CLI-generated local-gem checks. Individual Ruby tests still skip callable release on engine GC and callable-subscript arity; a passing harness does not make those capabilities supported.

## Function-call forms

| Call form | Python | Ruby | Ruby surface and evidence |
| --- | --- | --- | --- |
| Free function (sync) | ✅ | ✅ | Generated namespace methods call the engine: [`test_main_hello_world_returns_literal`][function-main], [`test_main_single_required_arg_round_trips`][function-main]. |
| Free function (async) | ✅ | ✅ | `_async` siblings return `Baml::Call[T]`; `.wait` returns the result: [`test_cancellation_async_call_returns_none`][cancellation], [`test_four_call_forms_async`][invocation]. |
| Static method | ✅ | ✅ | Generated class methods and `_async` siblings: [`test_methods_on_classes_static_create_round_trips`][methods], [`test_methods_on_classes_static_create_async_round_trips`][methods]. |
| Instance method | ✅ | ✅ | Generated instance methods encode the receiver: [`test_methods_on_classes_instance_greet_with_arg_round_trips`][methods], [`test_methods_on_classes_instance_greet_async_with_arg_round_trips`][methods]. |
| Required args (positional) | ✅ | ✅ | Required parameters are positional: [`test_main_single_required_arg_round_trips`][function-main]. Multiple arguments: [`test_host_callables_two_arg_callable_unpacks_positional_args`][host-callables]. |
| Required args (keyword) | ✅ | n/a | Generated methods require positional arguments. Returned closures also accept named arguments, as tested by [`test_baml_closure_decodes_multiple_args_and_structured_return_values`][host-callables]. |
| Optional args (omitted → default) | ✅ | ✅ | Keywords default to `Baml::UNSET`; omitted values let BAML evaluate defaults: [`test_optional_args_runtime_matrix`][optional-args]. |
| Optional args (supplied) | ✅ | ✅ | Explicit values and `nil` differ from omission: [`test_optional_args_python_unset_and_none_differ_in_one_call`][optional-args], [`test_optional_args_opt_box_method_matrix`][optional-args]. Nullable parameters without defaults remain required: [`test_optional_args_negative_runtime_cases_reject`][optional-args]. |
| Streaming | ✅ | ✅ | `_stream` / `_stream_async` return `Baml::Stream[T]`. `next` returns a partial or generated `Done`; `each` and `final` are available: [`test_streaming_e2e_stream`][streaming], [`test_streaming_e2e_stream_async`][streaming]. Structured partials: [`test_streaming_e2e_stream_doc`][streaming], [`test_streaming_e2e_stream_doc_async`][streaming]. |
| `$build_request` companion | ✅ | ✅ | Ruby uses `_spec` / `_spec_async`, then `Baml::FunctionSpec#build_request` / `build_request_async`, not a direct `$build_request` method: [`test_streaming_e2e_stream`][streaming], [`test_streaming_e2e_stream_async`][streaming]. `FunctionSpec#call` / `call_async` run the spec, with an optional host-built `client:` override: [`test_function_spec_call_uses_the_default_or_a_host_built_client`][spec-call]. |
| Generic function / method (inferred) | ✅ | ✅ | Engine inference from values and receivers: [`test_generic_inference_identity_infers_primitives`][generic-inference], [`test_generic_inference_genericbox_pair_with_unbound_receiver_recovers_class_var`][generic-inference]. |
| Generic function / method (`_types=` kwarg) | ✅ | ✅ | Named tokens, e.g. `_types: { T: Integer }`: [`test_generic_calls_identity_explicit`][generic-calls], [`test_generic_calls_identity_async_explicit`][generic-calls], [`test_generic_calls_genericbox_pair_with_explicit`][generic-calls]. |
| Generic function / method (subscript) | ✅ | ❌ | No callable-subscript API; use `_types:`. [`test_generic_inference_make_triple_partial_subscript_requires_full_arity`][generic-inference] explicitly skips this surface. |
| Host callback param | ✅ | ✅ | Objects responding to `#call`, including lambdas, receive decoded arguments: [`test_host_callables_simple_sync_callable_returns_string`][host-callables], [`test_host_callables_class_callback_round_trips_pydantic_model`][host-callables]. Optional arguments use Ruby keywords: [`test_host_callables_optional_args_partially_set_deliver_by_name`][host-callables]. |

`_baml: Baml::Options.new(timeout_ms:, cancel:)` supplies per-call controls to free functions, methods and returned closures: [`test_four_call_forms`][invocation], [`test_methods_accept_controls`][invocation], [`test_returned_callable_accepts_controls`][invocation]. Trace options are unsupported: only `trace: nil` is accepted, and [`test_invalid_timeout_rejected`][invocation] checks rejection of a non-nil trace. Watcher declarations are not generated.

Sorbet erases `GenericBox[Integer]` at runtime. Use `Baml.bind_types(instance, Integer)` when a host-built instance must carry concrete type arguments; decoded instances retain them automatically. Explicit method bindings require a bound receiver: [`test_generic_calls_genericbox_pair_with_explicit`][generic-calls], [`test_generic_calls_instance_method_unparameterized_receiver_raises`][generic-calls]. `T::Struct#with` makes a new instance and drops the binding; bind the copy again when needed.

## Runtime behaviors

These rows describe what happens when a call returns, throws, or terminates.

| Runtime behavior | Python | Ruby | Ruby outcome and evidence |
| --- | --- | --- | --- |
| Normal return | ✅ | ✅ | Decodes the `ok` value: [`test_main_hello_world_returns_literal`][function-main], [`test_class_refs_round_trip_inner`][class-refs], [`test_streaming_e2e_stream_doc_collect_in_baml`][streaming]. |
| BAML error | ✅ (docs-only) | ✅ | Raises `Baml::Error < StandardError` with decoded `value`, `type_name`, `message` and `baml_trace`: [`test_errors_union_throws_preserves_class_name`][errors], [`test_errors_baml_error_carries_baml_trace`][errors]. BAML frames appear in Ruby's backtrace: [`test_errors_baml_trace_spliced_into_python_traceback`][errors]. |
| BAML panic | ✅ | ✅ | Raises `Baml::Panic < Exception`, not `StandardError`, with a decoded payload: [`test_errors_user_panic_surfaces_as_baml_panic`][errors]. Ordinary `rescue => e` does not catch it. |
| Host-callback error | ✅ | ✅ | Re-raises the original Ruby exception by identity: [`test_host_callables_throwing_callable_keyerror_round_trips_with_identity`][host-callables]. A callback's `Baml::Error` can be caught in BAML or return with typed fields: [`test_host_callables_throwing_callable_bamlerror_wrapping_codegenned_class_is_caught_in_baml`][host-callables], [`test_host_callables_throwing_callable_bamlerror_propagates_back_with_typed_fields`][host-callables]. |
| Cancellation | ✅ (async only) | ✅ | Tokens from `BamlSdk::Baml::Spawn::CancelToken.baml_new` cancel sync and async calls; `Call#cancel` cancels an async call. Cancellation raises `Baml::CancelledError < Baml::Panic`: [`test_cancellation_sync_cancel_via_call_context`][cancellation], [`test_cancellation_async_cancel_via_call_context`][cancellation], [`test_cancellation_async_cancel_via_task_cancel`][cancellation]. A `wait(timeout:)` timeout raises `Baml::WaitTimeout` without cancelling; `timeout_ms` cancels the engine call: [`test_cancellation_async_cancel_via_asyncio_timeout`][cancellation]. |
| OS exit | ✅ | ✅ | Exit panics terminate the Ruby process with the given exit code after flushing output, without Ruby `at_exit` hooks: [`test_exit_panic_flushes_piped_output_when_decoded`][bridge-call]. |

The fake-bridge test [`test_call_waiters_cache_outcomes_and_survive_interrupt_and_cancel`][bridge-call] checks multiple waiters, cached results and errors, an interrupted waiter, foreign-thread completion and a cancellation race. Host callbacks run on their own Ruby threads. Cancellation does not kill a running callback or free its resources before it returns: fake-bridge [`test_cancelled_host_callback_keeps_resources_until_proc_returns`][bridge-call]. Nested calls do not inherit the callback's invocation context.

Generated packages initialize on their first call or through `initialize!`. The [clean-app smoke script][gem-smoke] generates with `baml-cli bridge build`, then proves the first call initializes with embedded `baml.toml` metadata. Loading a different program in the same process and using an inherited runtime after fork raise errors: fixture-backed [`test_different_program`][loader], [`test_pid_check`][loader].

The `baml-bridge` gem is pure Ruby, with committed protobuf clients and dependencies on `ffi`, `google-protobuf` and `sorbet-runtime`. The [clean-app smoke script][gem-smoke], run by `gem::clean_app`, builds and installs it locally outside the checkout and calls an SDK generated by `baml-cli bridge build` with `language = "ruby/sorbet"`. The gem neither bundles nor downloads the native bridge; supply it through `BAML_BRIDGE_PATH` or the versioned `$BAML_HOME/bridges/` cache. Publishing and automatic bridge download remain out of scope.

## Static typing

The [shared Ruby harness][static-gate] runs `srb tc` on each of the five generated packages and its tests with Sorbet **0.6.13506**, pinned in a separate [test bundle][static-gemfile]. Every generated Ruby file, including bytecode and model declarations, uses `# typed: strict`. No SDK functions or models are recreated in test RBIs.

Strict consumers in the fixture overlays cover sync and async returns, stdlib methods, callbacks and returned callables, optional arguments, call controls, generics, streams, specs, bigint, bytes, media, unions, aliases, classes and enums. One negative consumer requires exactly one wrong-argument diagnostic (`7002`), so a regression to `T.untyped` fails the gate.

The gem ships the [boundary RBI][static-bridge], which describes the runtime-facing API, including call, stream and generic helpers; it does not recreate generated SDK declarations. On supported hosts, the [clean-app smoke script][gem-smoke] also runs `srb tc` on the installed app, using the installed gem's RBI and Tapioca's default `--ignore=vendor/`. Generated vendor packages live under `baml_sdk/__vendor/`, so that ignore does not hide them. The bridge's decoded return remains dynamic, so this gate proves generated declarations and consumer checking, not the runtime's adherence to BAML return types. Real-engine and replay tests cover runtime behavior separately, including recursion, forward references and symbol collisions.

Typing still has limits: literal values use their Ruby primitive types, recursive alias back-edges and JSON use `T.untyped`, and `_types:` token values are dynamic. Callable signatures accept typed Procs or `Baml::Closure`. Generated methods with callable parameters or results disable Sorbet's runtime signature checks so other callable objects also work. Other method signatures retain Sorbet's lazy validation.

The pinned checker runs on x86_64/arm64 macOS and x86_64/aarch64 glibc Linux. Windows, 32-bit Linux and musl hosts explicitly ignore the static test because no compatible binary is supplied; their runtime tests still run. Setup installs the checker under `target/ruby-sorbet-static-bundle` only on supported hosts, and installation failures there fail setup.

## Value kinds

Encode means Ruby → BAML; decode means BAML → Ruby. The generated-package tests make real calls.

| Value kind | Python | Ruby | Ruby value and evidence |
| --- | --- | --- | --- |
| Null | ✅ | ✅ | `nil`: [`test_primitives_round_trip_null`][primitives]. Void returns also become `nil`: [`test_void_no_op`][void]. |
| Bool | ✅ | ✅ | `true` / `false`: [`test_primitives_round_trip_bool`][primitives]. |
| Int (Int63) | ✅ | ✅ | `Integer` within −2⁶²..2⁶²−1: [`test_primitives_round_trip_int`][primitives]. |
| Bigint | ✅ | ✅ | Arbitrary-precision `Integer`: [`test_primitives_round_trip_bigint`][primitives] covers positive and negative 2⁸⁰ and the 2⁶⁴ boundary; [`test_primitives_return_bigint`][primitives] checks decode. |
| Float | ✅ | ✅ | `Float`: [`test_primitives_round_trip_float`][primitives]. Integer inputs widen only when exactly representable (`2**53 + 1` raises `TypeError`): [`test_integer_to_float_conversion_is_exact_at_any_magnitude`][bridge-encode]. |
| String | ✅ | ✅ | `String`: [`test_primitives_round_trip_string`][primitives]. |
| Bytes | ✅ | ✅ | Binary `String`, encoded using the declared bytes hint. When a union allows both string and bytes, binary encoding selects bytes: [`test_primitives_round_trip_uint8_array`][primitives] covers a real round trip and protocol selection through nested containers and aliases. |
| List | ✅ | ✅ | `Array`, including empty and mixed-element lists: [`test_lists_round_trip_ints`][lists], [`test_lists_round_trip_empty_list`][lists], [`test_lists_round_trip_union_list`][lists]. |
| Tuple | ✅ | ✅ | Frozen `Array` typed by position in Sorbet (`[Integer, String]`); any Array of the right length fills a tuple slot, and a returned tuple keeps its tuple type when passed back: [`test_tuples_round_trip_pair`][tuples], [`test_tuples_type_parameter_slots_use_the_carried_type`][tuples], [`test_tuples_stream_items`][tuple-streams]. Functions taking `unknown` are not generated, so the dynamic-value tuple tests are not ported. |
| Map | ✅ | ✅ | `Hash`; encoding refuses non-string keys with "map keys must be string": [`test_map_keys_are_strings_and_errors_carry_the_entry`][bridge-encode]. Round trips: [`test_maps_round_trip_simple_map`][maps], [`test_maps_round_trip_list_valued_map`][maps]. |
| Enum | ✅ | ✅ | Generated `T::Enum`: [`test_enums_round_trip_sentiment`][enums], [`test_enums_round_trip_sentiment_positive`][enums]. Dynamic enums are unsupported. |
| Class | ✅ | ✅ | Generated `T::Struct`, registered by BAML type name: [`test_class_refs_round_trip_inner`][class-refs], [`test_streaming_e2e_stream_doc_collect_in_baml`][streaming]. |
| Generic explicitly reified by BAML-known type | ✅ | ✅ | `Baml.bind_types` attaches runtime type arguments to generated generic structs: [`test_generic_calls_identity_explicit`][generic-calls]. Decoded type arguments are retained, including nested ones: [`test_generic_calls_make_int_box_reified`][generic-calls], [`test_generic_calls_make_nested_box_reified`][generic-calls]. |
| Generic implicitly reified by BAML-known type | ✅ | ✅ | The engine infers from unbound instance fields: [`test_generic_inference_identity_unbound_generic_instance_round_trips`][generic-inference], [`test_generic_inference_extract_fully_unbound_nested_pair_recovers_all_vars`][generic-inference]. |
| Generic reified by host-only type | ❌ (need more rules for serializing Python-only types) | ❌ | Unregistered Ruby objects cannot be encoded: [`test_generic_inference_host_only_object_not_encodable_from_python`][generic-inference]. |
| Union | ✅ (union metadata dropped) | ✅ | Decodes to the Ruby variant value; metadata is dropped. Ambiguous inputs, such as `[]` for `int[] \| string[]`, raise `TypeError` instead of choosing an arm. Generated signatures use `T.any` / `T.nilable`: [`test_unions_round_trip_null_to_end`][unions], [`test_unions_round_trip_optional_plus_null`][unions], [`test_unions_round_trip_union_container`][unions]. |
| BAML interface | ❌ | ❌ | No interface value support; affected declarations are not generated. |
| Media | ✅ | ✅ | Frozen value objects `Baml::Image`, `Audio`, `Video` and `Pdf`, not engine handles. URL round trips: [`test_media_round_trip_media`][media]. Base64, file contents, names, MIME types and local-file loading: [`test_handles_image_from_base64_roundtrips_payload`][handles]. |
| Stream | ✅ | ✅ | `Baml::Stream[T]` owns an engine handle and supports sync/async `next` and `final`, plus `each` and `close`: [`test_streaming_e2e_stream`][streaming], [`test_streaming_e2e_stream_async`][streaming]. |
| Host callable | ✅ | ✅ | Ruby callable objects and lambdas are registered and dispatched with decoded values: [`test_host_callables_simple_sync_callable_returns_string`][host-callables], [`test_host_callables_class_callback_round_trips_pydantic_model`][host-callables]. Release on engine GC remains unverified; [`test_host_callables_release_fires_on_drop_of_callable`][host-callables] is skipped. |
| Host callable (async) | ✅ (works, but returned coroutine is driven to completion on new asyncio event loop) | ❌ | Returned async work is not awaited by the bridge. [`test_host_callables_async_callable_runs_to_completion`][host-callables] joins its own thread with `.value`; it does not prove automatic async callback support. |
| BAML closure (function reference) | ❌ | ❌ | The runtime maps `FUNCTION_REF` handles to `Baml::Closure`, but no named Ruby test covers a bare BAML function reference. |
| BAML closure (closure / bound method / generic function / function) | ❌ | 🚧 | Returned closures support `call`, `call_async`, positional/keyword arguments and mutable captures: [`test_baml_closure_is_a_native_callable_with_host_language_arguments`][host-callables], [`test_baml_closure_decodes_multiple_args_and_structured_return_values`][host-callables], [`test_baml_closure_is_reusable_and_retains_mutable_captures`][host-callables]. Bound-method and generic-function values are not parity-verified; specialized closures reject `_types:`. |
| BAML type reference values | ❌ | ❌ | No first-class BAML type-value encoding or decoding. `Baml::Types` tokens are call metadata, not ordinary argument values. |
| BAML type definition values | ❌ | ❌ | No type-definition values. |
| Engine-owned values (`@@rust_type` classes): files, sockets, cancel tokens, etc. | ✅ | 🚧 | Generated as `Baml::Opaque` subclasses: methods but no fields, built only by BAML, equal when they refer to the same engine object. Files preserve cursor state: [`test_handles_open_file_returns_file_handle`][handles], [`test_handles_file_cursor_state_persists_across_calls`][handles]. HTTP response fields and methods: [`test_handles_http_get_response_fields_and_methods`][handles]. Socket values are not parity-verified. |
| Native exception thrown by a host callback | ✅ | ✅ | Opaque host-value keys preserve the original exception object and custom fields: [`test_host_callables_throwing_callable_custom_python_exception_round_trips_with_identity`][host-callables]. |
| Unused SDK heap handles (`Handle`) | 🚧 | 🚧 | Handles work inside tested streams and resources: [`test_streaming_e2e_stream`][streaming], [`test_handles_file_cursor_state_persists_across_calls`][handles]. Standalone unused heap-handle ownership and GC release are not parity-verified. |
| Unused SDK collector values (`Collector`) | 🚧 | ❌ | No collector wrapper or verified collector-value path. |
| Unused SDK prompt values (`PromptAst`) | 🚧 | ❌ | No prompt-value support. |
| BAML builtin type (`Future` / `UnscheduledFuture`) | ❌ | ❌ | No first-class engine future values. `Baml::Call` is the host call promise, not a BAML future value. |
| Arbitrary unsupported host object | ❌ | ❌ | Encoding raises `TypeError`: [`test_generic_inference_host_only_object_not_encodable_from_python`][generic-inference]. |
| Cyclic / self-referential objects | ❌ | ❌ | No cyclic-object encoding or identity preservation. Recursive type declarations and acyclic recursive values do not provide cycle handling. |

[function-main]: ../../../sdk_tests/crates/ruby_sorbet/function_calls/customizable/test_main.rb
[errors]: ../../../sdk_tests/crates/ruby_sorbet/function_calls/customizable/test_errors.rb
[streaming]: ../../../sdk_tests/crates/ruby_sorbet/llm_functions/customizable/test_streaming_e2e.rb
[spec-call]: ../../../sdk_tests/crates/ruby_sorbet/llm_functions/customizable/test_function_spec_call.rb
[class-refs]: ../../../sdk_tests/crates/ruby_sorbet/type_shapes/customizable/test_class_refs.rb
[void]: ../../../sdk_tests/crates/ruby_sorbet/type_shapes/customizable/test_void.rb
[bridge-call]: ../../../sdk_tests/crates/ruby_sorbet/test/bridge_call_test.rb
[bridge-encode]: ../../../sdk_tests/crates/ruby_sorbet/test/bridge_encode_test.rb
[static-gemfile]: ../../../sdk_tests/crates/ruby_sorbet/test/static/Gemfile
[static-bridge]: ../../ruby/bridge_ruby/rbi/baml.rbi
[static-gate]: ../../../sdk_tests/harness_runner/src/ruby_sorbet.rs
[methods]: ../../../sdk_tests/crates/ruby_sorbet/function_calls/customizable/test_methods_on_classes.rb
[optional-args]: ../../../sdk_tests/crates/ruby_sorbet/function_calls/customizable/test_optional_args.rb
[cancellation]: ../../../sdk_tests/crates/ruby_sorbet/function_calls/customizable/test_cancellation.rb
[invocation]: ../../../sdk_tests/crates/ruby_sorbet/function_calls/customizable/test_invocation.rb
[generic-calls]: ../../../sdk_tests/crates/ruby_sorbet/function_calls/customizable/test_generic_calls.rb
[generic-inference]: ../../../sdk_tests/crates/ruby_sorbet/function_calls/customizable/test_generic_inference.rb
[host-callables]: ../../../sdk_tests/crates/ruby_sorbet/function_calls/customizable/test_host_callables.rb
[primitives]: ../../../sdk_tests/crates/ruby_sorbet/type_shapes/customizable/test_primitives.rb
[tuples]: ../../../sdk_tests/crates/ruby_sorbet/type_shapes/customizable/test_tuples.rb
[tuple-streams]: ../../../sdk_tests/crates/ruby_sorbet/llm_functions/customizable/test_tuple_streams.rb
[lists]: ../../../sdk_tests/crates/ruby_sorbet/type_shapes/customizable/test_lists.rb
[maps]: ../../../sdk_tests/crates/ruby_sorbet/type_shapes/customizable/test_maps.rb
[enums]: ../../../sdk_tests/crates/ruby_sorbet/type_shapes/customizable/test_enums.rb
[unions]: ../../../sdk_tests/crates/ruby_sorbet/type_shapes/customizable/test_unions.rb
[media]: ../../../sdk_tests/crates/ruby_sorbet/type_shapes/customizable/test_media.rb
[handles]: ../../../sdk_tests/crates/ruby_sorbet/type_shapes/customizable/test_handles.rb
[loader]: ../../../sdk_tests/crates/ruby_sorbet/test/bridge_loader_test.rb
[gem-smoke]: ../../../sdk_tests/crates/ruby_sorbet/test/gem_smoke.rb
