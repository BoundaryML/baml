# BAML 0.26.1 release inventory

Lower: `baml-language-0.26.0` (`1dd28347d15b2df0743ce2b02e33d40117ee20a3`). Upper: `origin/canary` resolved once to `087194e9e26df1b3b94f58e664908b42ec2f28e7`. The range is lower-exclusive and upper-inclusive. Target: BAML 0.26.1, dated 2026-12-01.

The published [canary manifest](https://pkg.boundaryml.com/manifest/v1/canary.json) was checked on 2026-12-01. It identifies 0.26.0, released 2026-11-20T23:04:45Z. The nightly manifest points to 0.26.1-nightly.20261127.a; it is not the previous canary. The checked-in release.toml at the upper SHA still says 0.26.0. The pre-existing 0.26.1 version bump was committed as 03336e9e17710f45ee9cc83f85c59c1685616c93 and is tracked in [release PR #5835](https://github.com/BoundaryML/baml/pull/5835). It is excluded from the changelog PR.

`git fetch origin --tags` preceded resolution. All inventory and net-effect checks use the two fixed SHAs above. No lower/upper references were supplied by the user.

## Complete commit inventory

| Commit | PR | Disposition |
| --- | --- | --- |
| `3dc9ca213e8e23e2b7912a0512c1a938efe40120` | [#5746](https://github.com/BoundaryML/baml/pull/5746) — Lower the default GC min_growth from 32 MiB to 8 MiB | Retained: gc-default |
| `ae11385a781c2b61a13fde186962132bbf1835fc` | [#5748](https://github.com/BoundaryML/baml/pull/5748) — Add gcbench, a garbage-collector benchmark for the VM | Developer-only GC benchmark tooling. No runtime or installed-artifact behavior changes. |
| `1cdcad6c27aa52809afe11458b40b320abe47404` | [#5756](https://github.com/BoundaryML/baml/pull/5756) — Changelog 0.26.0 | Publishes the previous release notes. No new language or SDK behavior. |
| `fa37422abac05bb15b49f346cf3446fcc17a759a` | [#5749](https://github.com/BoundaryML/baml/pull/5749) — Various fixes for the new parser | Retained: parser-migration, parser-recovery |
| `1d3f8e09bed6d22ca36f50081f2ce7eb7238c8b9` | [#5760](https://github.com/BoundaryML/baml/pull/5760) — Website: live BAML editors and the /baml page (unpublished); remove /bamlcode | Retained: practice-pages |
| `969da764fa7bbfa58d8dbae827a277d19bae3ca1` | [#5759](https://github.com/BoundaryML/baml/pull/5759) — Bring cargo hawk back to zero findings | Removes unreachable internal Rust helpers and fixes the internal dead-code audit. Checked SDK-adjacent diffs: no installed bridge API or behavior changes. |
| `b4ad94c61766701b137b47d4ebbe2ca1460e3980` | [#5734](https://github.com/BoundaryML/baml/pull/5734) — feat(telemetry): register builds and upload source to BCS (BEP-088) | Retained: build-registration |
| `ba251c300184db86f9ea4433a698be61d08f6d92` | [#5761](https://github.com/BoundaryML/baml/pull/5761) — Resolve alias-typed fields in chained paths | Retained: alias-paths |
| `eb906a29a944bf77dacfc9a0f8b6568e6e33a614` | [#5764](https://github.com/BoundaryML/baml/pull/5764) — Rename the interface-view operator from `.as<T>` to `.upcast<T>()` | Retained: upcast |
| `2ab9b90e9475a841566d364263ecbf3548d486dc` | [#5767](https://github.com/BoundaryML/baml/pull/5767) — Bump default OpenAI images model to gpt-image-2.6-sunburst | Retained: image-default |
| `28d32ab3cc16065938eb067d651c8ab9458db990` | [#5771](https://github.com/BoundaryML/baml/pull/5771) — Website: switch the Boundary logo back to the gate | Website branding only. No BAML language, SDK, editor, or installation change. |
| `b5ed6996838e4e09abd70d791ed1909ff9ca5841` | [#5769](https://github.com/BoundaryML/baml/pull/5769) — Let OpenAI chat-completions clients send a PDF URL as a URL | Retained: pdf-url |
| `209c864104f3edbebdac5de451eb247ff17c5a3f` | [#5768](https://github.com/BoundaryML/baml/pull/5768) — Retry requests the provider rejected with an HTTP status | Retained: retry-http |
| `49d880fd15d1251a769ef5a755f7b0b97481c37e` | [#5770](https://github.com/BoundaryML/baml/pull/5770) — Make one request when a reply fails to parse: default schema_attempts to 1 | Retained: schema-attempts |
| `63285bee9cc0278f3c6b14e68b079e032e16bc2f` | [#5757](https://github.com/BoundaryML/baml/pull/5757) — Packed binaries should respect `BAML_LOG` | Retained: packed-logs, log-file |
| `37c501459d9b3f5ff9fc4e006687e74aae314552` | [#5765](https://github.com/BoundaryML/baml/pull/5765) — Add spread to list and map literals | Retained: spread |
| `dd7bc974eee07b442d1b0b3061d7990d0e0adc81` | [#5788](https://github.com/BoundaryML/baml/pull/5788) — Stop E0097 from flagging a throws clause that names a type alias | Retained: throws-alias |
| `c6176c3e9597abf2d6ef12624e561b33c47c7336` | [#5688](https://github.com/BoundaryML/baml/pull/5688) — mir: the O2 optimizer works across calls, and an object with cleanup is never dropped | Retained: o2, trace-inlining, cleanup |
| `c80a7a8bb00f9438a9f83934dbf3db912a0e4d62` | [#5701](https://github.com/BoundaryML/baml/pull/5701) — int: a BAML int is a signed 64-bit integer that wraps on overflow | Retained: int64 |
| `32bdc3089708d5dd7548cea35a0e6fa724372bd7` | [#5753](https://github.com/BoundaryML/baml/pull/5753) — mir: a method call on a field chain gives the receiver the field's type | Corrects a MIR temporary type label. The shipped interpreter does not consume that label. No program-output change; the Rust compilation backend is subsequently removed by #5834. |
| `799ad9c465296ff6c70a967f8474f8c2fbf497b1` | [#5754](https://github.com/BoundaryML/baml/pull/5754) — stdlib: a uint8array has a fixed length, and push and pop are removed | Retained: fixed-bytes |
| `72df6521aab6599cd6f8e8e06d7d416a230c68fc` | [#5834](https://github.com/BoundaryML/baml/pull/5834) — Remove rust backend | Retained: remove-rust-backend |
| `087194e9e26df1b3b94f58e664908b42ec2f28e7` | [#5682](https://github.com/BoundaryML/baml/pull/5682) — feat: add tuple stdlib adapters and lazy map iteration | Retained: tuple-adapters, lazy-map-migration, nullable-sort |

23 commits and 23 merged PRs were reviewed. None is v0-only. Five are excluded from the public effect list. All 23 remain in the v1 attribution audit. The inventory includes website, SDK, packaging, editor, documentation, and workflow effects outside baml_language/.

## Supplemental language-only inventory

```text
3dc9ca213e8e23e2b7912a0512c1a938efe40120 Lower the default GC min_growth from 32 MiB to 8 MiB (#5746)
ae11385a781c2b61a13fde186962132bbf1835fc Add gcbench, a garbage-collector benchmark for the VM (#5748)
fa37422abac05bb15b49f346cf3446fcc17a759a Various fixes for the new parser (#5749)
969da764fa7bbfa58d8dbae827a277d19bae3ca1 Bring cargo hawk back to zero findings (#5759)
b4ad94c61766701b137b47d4ebbe2ca1460e3980 feat(telemetry): register builds and upload source to BCS (BEP-088) (#5734)
ba251c300184db86f9ea4433a698be61d08f6d92 Resolve alias-typed fields in chained paths (#5761)
eb906a29a944bf77dacfc9a0f8b6568e6e33a614 Rename the interface-view operator from `.as<T>` to `.upcast<T>()` (#5764)
2ab9b90e9475a841566d364263ecbf3548d486dc Bump default OpenAI images model to gpt-image-2.6-sunburst (#5767)
b5ed6996838e4e09abd70d791ed1909ff9ca5841 Let OpenAI chat-completions clients send a PDF URL as a URL (#5769)
209c864104f3edbebdac5de451eb247ff17c5a3f Retry requests the provider rejected with an HTTP status (#5768)
49d880fd15d1251a769ef5a755f7b0b97481c37e Make one request when a reply fails to parse: default schema_attempts to 1 (#5770)
63285bee9cc0278f3c6b14e68b079e032e16bc2f Packed binaries should respect `BAML_LOG` (#5757)
37c501459d9b3f5ff9fc4e006687e74aae314552 Add spread to list and map literals (#5765)
dd7bc974eee07b442d1b0b3061d7990d0e0adc81 Stop E0097 from flagging a throws clause that names a type alias (#5788)
c6176c3e9597abf2d6ef12624e561b33c47c7336 mir: the O2 optimizer works across calls, and an object with cleanup is never dropped (#5688)
c80a7a8bb00f9438a9f83934dbf3db912a0e4d62 int: a BAML int is a signed 64-bit integer that wraps on overflow (#5701)
32bdc3089708d5dd7548cea35a0e6fa724372bd7 mir: a method call on a field chain gives the receiver the field's type (#5753)
799ad9c465296ff6c70a967f8474f8c2fbf497b1 stdlib: a uint8array has a fixed length, and push and pop are removed (#5754)
72df6521aab6599cd6f8e8e06d7d416a230c68fc Remove rust backend (#5834)
087194e9e26df1b3b94f58e664908b42ec2f28e7 feat: add tuple stdlib adapters and lazy map iteration (#5682)
```

## Evidence and validation

Merged diffs and final source were checked against the upper SHA. PR bodies and every issue comment, review, and inline review were fetched with the authenticated GitHub CLI. The follow-up checklist records the issue/Linear audit and publication gates.

The current compiler and pack host were built locally from the pinned source with the existing 0.26.1 version-only worktree edits. Compiler source is unchanged. Examples are checked against this compiler; migration examples are also checked with the published 0.26.0 toolchain where meaningful. Compilation alone does not establish execution or provider success. Validation results are recorded below.

Performance evidence: #5688 has surviving static bytecode tests at the pinned upper revision. The earlier 1.43× study measured c06ccda2d7 against 0bb3b9fe6f in fasttest, not this release against 0.26.0. Earlier 1.48× results include superseded fused-instruction work and are not used. #5746 reports a five-round packed-program study (roughly 20% lower peak memory on nine allocation-heavy workloads per platform, with small/noisy CPU differences), but does not identify an exact measured revision and build profile. The public post therefore documents the changed GC policy without publishing those percentages as release measurements.

## Validation results

- Built `baml_cli` and `baml_pack_host` in Cargo's debug profile from the pinned compiler source plus the version-only release bump. The published 0.26.0 macOS ARM64 toolchain provided the lower comparison.
- Checked all 24 fenced BAML examples. Nine migration-before examples compile with 0.26.0. Fourteen valid final examples compile with the target compiler. The remaining example intentionally contains a quoted constructor key and missing loop semicolon; the target compiler reports both errors. The quoted-key form was already rejected by 0.26.0, so the post explicitly identifies it as an existing error with a better diagnostic.
- Cross-checked the nine migration-before examples with the target compiler. Old map-array returns, `.as<T>`, and byte-array `push` are rejected. Other before examples remain syntactically valid but have behavior changes described in the post. The old `IntegerOverflow` catch triggers a compiler panic in `baml_compiler2_mir/src/inference_provider.rs:98` rather than a clean error. This is a known target-compiler limitation, not a passing validation. The post tells users to remove the pattern before checking. The explicit range-check replacement passes.
- Executed the spread and tuple-adapter examples and checked their displayed values. Executed full-width integer wrap, fixed byte-buffer writes, and recursive-alias field read/write probes. The latter returns 8 after writing through the alias.
- Executed both parser migrations at both boundaries. With `a = 2`, `b = 3`, `~a * b` returns -7 on 0.26.0 and -9 at the upper boundary; `~(a * b)` returns -7 on both. `10` followed by a newline, a standalone minus, another newline, and `1` returns -1 on 0.26.0 and 9 at the upper boundary. Adding a statement semicolon and writing `-1` preserves -1 on both.
- Ran 75 existing Rust integration tests in `optimizer_scalar_replace`, `inliner`, `array_helpers`, `finalizable_instances`, and `for_in`. All passed. These execute programs, check cleanup and tracebacks, and validate final static allocation counts; they are not latency benchmarks.
- Ran 154 offline BAML tests selected from `alias_field_paths`, `throw_context`, `maps`, `iter`, nullable sorting, and `llm_agent_schema_attempts`. All passed. The schema-attempt tests execute scripted clients and verify invocation counts and the original failed reply.
- Ran 86 offline BAML tests from `llm_openai_chat`, `llm_error_taxonomy`, and the image default-model test. All passed. PDF pass-through and HTTP retry behavior are exercised against local mock HTTP servers. No live provider call was made; the image default check does not establish provider availability.
- Packed a local executable with the built pack host and executed it. At `BAML_LOG=off`, stdout is `"done"` and stderr is empty. At `BAML_LOG=info`, stdout is still `"done"` and stderr contains the error and info log events.
- Compiled the release post as MDX with GFM/frontmatter support. Executed the repository's actual `getPosts`/`getPost` loader against the website content: the release is listed and routable, while the `isPublished: false` checklist is absent and cannot be resolved as a post. A full Next.js production build was not run locally.

Reproducible core commands, from `baml_language/` after building the pinned toolchain:

```sh
cargo build -p baml_cli -p baml_pack_host
cargo test -p baml_tests --test optimizer_scalar_replace --test inliner --test array_helpers --test finalizable_instances --test for_in
BAML_TELEMETRY=off target/debug/baml-cli test --project-dir crates/baml_tests/baml_src -i '.alias_field_paths::' -i '.throw_context::' -i '.maps::' -i '.iter::' -i '.arrays::array_sort_by_key_preserves_nullable_elements' -i '.llm_agent_schema_attempts::' -x '::live::' --test-timeout 30s --max-concurrency 4
BAML_TELEMETRY=off target/debug/baml-cli test --project-dir crates/baml_tests/baml_src -i '.llm_openai_chat::' -i '.llm_error_taxonomy::' -i '.llm_images::openai_images_default_model' -x '::live::' --test-timeout 30s --max-concurrency 4
```
