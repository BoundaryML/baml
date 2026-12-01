# BAML 0.26.1: user effects by PR

Lower: `baml-language-0.26.0` (`1dd28347d15b2df0743ce2b02e33d40117ee20a3`). Upper: `origin/canary` resolved once to `087194e9e26df1b3b94f58e664908b42ec2f28e7`. The range is lower-exclusive and upper-inclusive. Target: BAML 0.26.1, dated 2026-12-01.

Each effect ID is classified exactly once. A PR may have distinct effects in different categories. Evidence names refer to the final source at the pinned upper boundary.

## [#5746](https://github.com/BoundaryML/baml/pull/5746)

- `gc-default` — **FEATURE**: The default GC min_growth decreases from 32MiB to 8MiB. The growth multiplier remains 4. Users can restore the old allowance with BAML_GC_MIN_GROWTH=32MiB or [pack.gc].min_growth.
- Evidence for `gc-default`: baml_language/crates/bex_heap/src/gc_policy.rs; DEFAULT_MIN_GROWTH remains 8MiB at the upper boundary.

## [#5749](https://github.com/BoundaryML/baml/pull/5749)

- `parser-migration` — **BREAKING_CHANGE**: Hyphens split names from subtraction. Class-constructor keys must be unquoted. C-style for headers require two semicolons. Prefix operators bind above binary operators. A line-opening minus separated from its operand continues the previous expression. Unsupported ++/-- tokens are removed; --x is two negations. Rename hyphenated identifiers, fix keys and headers, and use parentheses or statement semicolons to preserve intended grouping.
- Evidence for `parser-migration`: baml_parser lexer/parse and formatter diffs; parser fixtures at the upper boundary.

- `parser-recovery` — **BUGFIX**: A BOM is whitespace. Malformed header comments and excessive nesting produce diagnostics instead of crashing. Generic lookahead skips parenthesized comparisons correctly.
- Evidence for `parser-recovery`: baml_parser/src/tests.rs and baml_lexer tests at the upper boundary.

## [#5760](https://github.com/BoundaryML/baml/pull/5760)

- `practice-pages` — **BREAKING_CHANGE**: The website removes /bamlcode and its problem pages. They redirect to the homepage. Update old links and bookmarks. /baml remains unpublished, so do not advertise the live-editor implementation as a released page.
- Evidence for `practice-pages`: typescript2/app-website/next.config.mjs and removed app routes; production-only /baml redirect remains.

## [#5734](https://github.com/BoundaryML/baml/pull/5734)

- `build-registration` — **BREAKING_CHANGE**: Cloud-enabled builds register and upload normalized source by default. Set [boundary].upload_source = false before building to keep source local. Metadata still registers. Registered artifacts carry build identity and git details. Build IDs can make repeated generated/packed output differ. pack/generate warn and continue on registration failure. Dynamic builds register but their spans are not individually linked.
- Evidence for `build-registration`: baml_cli/src/build_record.rs and cloud_config.rs; bex_project build registration; btel_bcs and artifact policy diffs. upload_source defaults true; omit_source propagates into artifact policy.

## [#5761](https://github.com/BoundaryML/baml/pull/5761)

- `alias-paths` — **BUGFIX**: Chained reads and writes through class aliases that reach recursive types no longer fail with expected map, got instance or an internal compiler error.
- Evidence for `alias-paths`: baml_compiler2_mir/src/lower.rs; ns_alias_field_paths runtime corpus.

## [#5764](https://github.com/BoundaryML/baml/pull/5764)

- `upcast` — **BREAKING_CHANGE**: BAML interface views use `value.upcast<Interface>()` instead of `value.as<Interface>`. Empty parentheses are required. Update BAML call sites; host SDK casts and associated-type projections keep their names.
- Evidence for `upcast`: baml_parser UpcastExpr; baml_fmt; interface runtime fixtures; SDK host APIs are unchanged.

## [#5767](https://github.com/BoundaryML/baml/pull/5767)

- `image-default` — **BUGFIX**: openai.ImageClient.new defaults to gpt-image-2.6-sunburst. Explicit old model arguments must be updated manually. vercel.AiGatewayImageClient is unchanged. No live provider success is inferred from the constructor/default test.
- Evidence for `image-default`: baml_std/openai/images.baml and ns_llm_images; exact model verified at the upper boundary.

## [#5769](https://github.com/BoundaryML/baml/pull/5769)

- `pdf-url` — **FEATURE**: openai.GenericClient.new and openai.ChatClient.new accept inline_pdf_urls = false. PDF URLs then pass to compatible endpoints without a host fetch. The default stays true. Existing byte content stays inline. Azure, Ollama, and OpenRouter do not expose the option.
- Evidence for `pdf-url`: baml_std/openai/{generic,chat}.baml and openai/ns_internal/chat.baml; public parameter and request shape verified.

## [#5768](https://github.com/BoundaryML/baml/pull/5768)

- `retry-http` — **BREAKING_CHANGE**: Retry now retries InvalidRequest with a provider status, including 401/403/404. Status-less local failures are not retried. Set a custom retry_if to preserve the old behavior. Default max_attempts remains 3. Fallback is unchanged.
- Evidence for `retry-http`: baml_std/ai/ns_clients/clients.baml; default_retry_judgment and Retry.new signatures verified.

## [#5770](https://github.com/BoundaryML/baml/pull/5770)

- `schema-attempts` — **BREAKING_CHANGE**: ai.Agent.new defaults schema_attempts to 1. Plain calls and FunctionSpec.call now return the first ParseFailed without a schema re-ask. Opt in through ai.Agent.new(schema_attempts = 2).run(Fn@spec(...)).value when the old re-ask is required. Streaming remains one attempt.
- Evidence for `schema-attempts`: baml_std/ai/runner.baml; schema_attempts default is 1 and run returns a result with .value.

## [#5757](https://github.com/BoundaryML/baml/pull/5757)

- `packed-logs` — **BUGFIX**: Packed executables respect BAML_LOG for stderr logging. The default is off. Rebuild and set a level to enable logs. Generated SDK host logging is outside this change.
- Evidence for `packed-logs`: baml_pack_host startup and baml_exec/src/log_output.rs; packed log test.

- `log-file` — **BREAKING_CHANGE**: The parsed-but-unused baml run --log-file flag is removed. Remove it from scripts. Redirect run stdout or packed executable stderr to capture output.
- Evidence for `log-file`: baml_cli/src/run_command.rs removes log_file; shared LogOutput preserves stdout for run and stderr for packed programs.

## [#5765](https://github.com/BoundaryML/baml/pull/5765)

- `spread` — **FEATURE**: List and map literals accept ... spreads. They shallow-copy into a fresh container in source order. Later map entries replace equal keys without moving their insertion position. Map spread retains an atomic entry snapshot even after #5682 makes public map iterators lazy. Nullable and union operands require narrowing or a default. Call-argument spread is not added.
- Evidence for `spread`: compiler parser/type checking/lowering; Map._entries remains the private snapshot primitive at the upper boundary.

## [#5788](https://github.com/BoundaryML/baml/pull/5788)

- `throws-alias` — **BUGFIX**: E0097 no longer falsely marks a throws alias as extraneous when one or more members are thrown or rethrown. An entirely unused alias still warns using its alias name.
- Evidence for `throws-alias`: baml_compiler2_hir_ty throws-contract coverage and ns_throw_context corpus; issue #5787.

## [#5688](https://github.com/BoundaryML/baml/pull/5688)

- `o2` — **FEATURE**: O2 inlines small calls, replaces temporary class allocations, devirtualizes known receivers, rotates loops, and lowers array helpers with visible closures to loops. Use final static instruction-count tests instead of claiming the earlier speedtest ratio for this release.
- Evidence for `o2`: baml_compiler2_mir optimizer and baml_tests/tests/{inliner,optimizer_scalar_replace,array_helpers,for_in}.rs remain after #5834. O1 basic allocates once; O2 zero times.

- `trace-inlining` — **BREAKING_CHANGE**: Inlined functions have no separate span or profiler row. Inlined frames remain in error tracebacks. Frame counts, recursion-depth behavior, and stepping may differ. Declare /// baml:$trace=trace.span on functions that must retain a span.
- Evidence for `trace-inlining`: inliner eligibility rules honor declared trace hooks at the upper boundary; runtime stack reconstruction tests.

- `cleanup` — **BUGFIX**: Unused instances with cleanup are still constructed and finalized at every optimization level.
- Evidence for `cleanup`: Rvalue::can_discard honors finalizable aggregates; finalizable_instances tests verify runtime behavior.

## [#5701](https://github.com/BoundaryML/baml/pull/5701)

- `int64` — **BREAKING_CHANGE**: int uses the full signed 64-bit range. Arithmetic wraps. IntegerOverflow is removed. Replace panic catches with range checks or bigint. Revisit JSON int/bigint distinctions, seeded RNG expectations, hashes, and artifact/SDK generation. Float coercion at 2^63 fails instead of saturating. TimeZoneOffset validates large components before conversion.
- Evidence for `int64`: baml_type integer bounds, VM arithmetic, SDK conversion/generation, parsers, random, and timezone diffs inspected. No intermediate 63-bit behavior survives at the upper boundary.

## [#5754](https://github.com/BoundaryML/baml/pull/5754)

- `fixed-bytes` — **BREAKING_CHANGE**: uint8array is fixed-length. push and pop are removed. Use zeroes and indexed writes, int[] plus from_array, or assign new buffers from concat/slice.
- Evidence for `fixed-bytes`: baml_std/baml/uint8array.baml and runtime natives; removed APIs absent at the upper boundary.

## [#5834](https://github.com/BoundaryML/baml/pull/5834)

- `remove-rust-backend` — **BREAKING_CHANGE**: The experimental Rust compilation backend is removed. Remove --rust, --rust-workspace, --rust-build-dir, and --rust-profile from pack scripts. Repack through the bytecode VM and benchmark former native workloads. The Rust SDK remains.
- Evidence for `remove-rust-backend`: baml_cli pack arguments and writer; baml_compiler2_rust and compiled_rt removed. SDK generator and bridge remain in workspace.

## [#5682](https://github.com/BoundaryML/baml/pull/5682)

- `tuple-adapters` — **FEATURE**: Maps implement `Iterable<Item = (K, V), Error = never>`. entries(), enumerate(), zip(), partition(), unzip(), and baml.Map.from_entries use tuple pairs. Adapters preserve nullable items and source errors. zip pulls left first and can consume an unmatched left item.
- Evidence for `tuple-adapters`: baml_std/baml/ns_iter/iter.baml and containers.baml final signatures. Public provider request records remain records. Compiler/SDK tuple metadata changes support these APIs.

- `lazy-map-migration` — **BREAKING_CHANGE**: Map.keys and Map.values return lazy iterators rather than arrays. Add collect() for arrays and snapshots. Prevent map writes from any task during traversal. Creating adapters does not copy the whole map.
- Evidence for `lazy-map-migration`: containers.baml keys/values return Iterator, entries uses MapIterator, and _entry_at reads one pair. Private _entries still snapshots for spreads.

- `nullable-sort` — **BUGFIX**: sort_by_key preserves nullable elements by sorting key-element tuples.
- Evidence for `nullable-sort`: containers.baml and tuple_stdlib tests at the upper boundary.
