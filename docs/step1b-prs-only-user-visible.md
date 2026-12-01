# BAML 0.26.1: PRs with user-visible effects

Lower: `baml-language-0.26.0` (`1dd28347d15b2df0743ce2b02e33d40117ee20a3`). Upper: `origin/canary` resolved once to `087194e9e26df1b3b94f58e664908b42ec2f28e7`. The range is lower-exclusive and upper-inclusive. Target: BAML 0.26.1, dated 2026-12-01.

- [#5746](https://github.com/BoundaryML/baml/pull/5746): Lower the default GC min_growth from 32 MiB to 8 MiB.
- [#5749](https://github.com/BoundaryML/baml/pull/5749): Various fixes for the new parser.
- [#5760](https://github.com/BoundaryML/baml/pull/5760): Website: live BAML editors and the /baml page (unpublished); remove /bamlcode.
- [#5734](https://github.com/BoundaryML/baml/pull/5734): feat(telemetry): register builds and upload source to BCS (BEP-088).
- [#5761](https://github.com/BoundaryML/baml/pull/5761): Resolve alias-typed fields in chained paths.
- [#5764](https://github.com/BoundaryML/baml/pull/5764): Rename the interface-view operator from `.as<T>` to `.upcast<T>()`.
- [#5767](https://github.com/BoundaryML/baml/pull/5767): Bump default OpenAI images model to gpt-image-2.6-sunburst.
- [#5769](https://github.com/BoundaryML/baml/pull/5769): Let OpenAI chat-completions clients send a PDF URL as a URL.
- [#5768](https://github.com/BoundaryML/baml/pull/5768): Retry requests the provider rejected with an HTTP status.
- [#5770](https://github.com/BoundaryML/baml/pull/5770): Make one request when a reply fails to parse: default schema_attempts to 1.
- [#5757](https://github.com/BoundaryML/baml/pull/5757): Packed binaries should respect `BAML_LOG`.
- [#5765](https://github.com/BoundaryML/baml/pull/5765): Add spread to list and map literals.
- [#5788](https://github.com/BoundaryML/baml/pull/5788): Stop E0097 from flagging a throws clause that names a type alias.
- [#5688](https://github.com/BoundaryML/baml/pull/5688): mir: the O2 optimizer works across calls, and an object with cleanup is never dropped.
- [#5701](https://github.com/BoundaryML/baml/pull/5701): int: a BAML int is a signed 64-bit integer that wraps on overflow.
- [#5754](https://github.com/BoundaryML/baml/pull/5754): stdlib: a uint8array has a fixed length, and push and pop are removed.
- [#5834](https://github.com/BoundaryML/baml/pull/5834): Remove rust backend.
- [#5682](https://github.com/BoundaryML/baml/pull/5682): feat: add tuple stdlib adapters and lazy map iteration.

Exclusions and the full v1 attribution inventory are in [step1a-release-inventory.md](step1a-release-inventory.md). Inclusion does not mean every implementation detail is a separate public feature.
