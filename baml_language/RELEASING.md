# BAML Language Releases

> [!WARNING]
> **BAML v0 maintenance:** BAML v0 code and release workflows live in [`BoundaryML/baml0`](https://github.com/BoundaryML/baml0), **not** this repository — however, shipped v0 Go, Rust, IDE, and playground installs still depend on historical `0.x.y` / `v0.x.y` tags and GitHub Releases on `BoundaryML/baml`. See [RELEASING.v0.md](../RELEASING.v0.md) before touching v0 tags, releases, or publishing credentials.

To see the status of the latest ongoing release, visit the status page for [`release-baml-language.yml`](https://github.com/BoundaryML/baml/actions/workflows/release-baml-language.yml). Release success and failure notifications are posted automatically to Slack `#general`.

**The current oncall is responsible for getting a canary release out every Friday and for investigating all failed releases.**

Unless noted otherwise, command paths such as `scripts/...` are relative to the repository root.

## Table of contents

- [Release pipeline overview](#release-pipeline-overview)
- [Nightly release](#nightly-release)
- [Canary release](#canary-release)
- [What gets published](#what-gets-published)
- [BAML wrapper releases](#baml-wrapper-releases)
- [Dry runs](#dry-runs)

## Release pipeline overview

Both the nightly and canary channels run through [release-baml-language.yml](../.github/workflows/release-baml-language.yml):

1. A trigger dispatches `release-baml-language.yml` at the commit's immutable `baml-language-source-<sha>` tag with the channel, planned version, source SHA, and source CI run ID. (The trigger is the primary difference between nightly and canary.)
2. `plan` attests that the source CI run (`CI - BAML Language` in [ci.yaml](../.github/workflows/ci.yaml)) succeeded on `main`, independently computes and verifies the release plan against the requested version, and checks whether [wrapper/baml.toml](wrapper/baml.toml)'s `[package].version` differs from the currently published `pkg.boundaryml.com/manifest/v1/wrapper.json`.
3. Build and pre-publish verification jobs run in parallel (using the toolchain matrix generated from [release/platforms.json](../release/platforms.json)): toolchain archives (`build-toolchain`), platform-neutral VSIX (`build-vsix`), BAML wrapper (`build-baml-wrapper`), `verify-native-toolchain`, `wrapper-tests`, `build-go-sdk`, and `build-rust-sdk`. `all-builds` gates publication and verifies commit provenance on built artifacts via `tools/release-fingerprints`.
4. First-stage immutable publishers run in parallel after `all-builds`:
   - `publish-toolchain-release`: uploads toolchain archives, VSIX, and `.sha256` sidecars to GitHub release `baml-language-<version>` using `--target <source_sha>` so the tag always points to the built commit.
   - `publish-crates-io`: verifies reproducible bytes against the built `.crate` and publishes `baml_native` to crates.io via Trusted Publishing.
   - When the wrapper version changed: `publish-wrapper-release` (`baml-wrapper-<version>` GitHub release and tag), `publish-homebrew` (`BoundaryML/homebrew-tap`), `publish-aur` (`baml` and `baml-bin`), and `publish-winget` (`BoundaryML.BAML` PR via `komac`).
5. `release-prerequisites-complete` requires every enabled first-stage publisher to succeed (`publish-toolchain-release` and `publish-crates-io`, plus `publish-wrapper-release`, `publish-homebrew`, and `publish-aur` when the wrapper changed; `publish-winget` submits an external PR and does not gate this step).
6. `publish-pkg-boundaryml-com` uploads the immutable version manifest (`pkg.boundaryml.com/manifest/v1/version/<version>.json`), `manifest/v1/wrapper.json` (when the wrapper changed), `install.sh`, `install.ps1`, and `index.html`.
7. `publish-go-sdk` verifies the live exact-version manifest and pushes immutable tags (`<go_version>` and `bamllib/<go_version>`) to `BoundaryML/baml-go`, followed by `smoke-go-release` (macOS and Linux) and `release-complete`.
8. `publish-developer-docs` installs the published toolchain, validates snippets, publishes the immutable reference to `developer.boundaryml.com`, verifies it via the runtime reader and live SSR, and promotes the documentation channel alias.
9. `publish-pkg-channel` promotes the mutable channel manifest (`manifest/v1/canary.json` or `manifest/v1/nightly.json`).
10. `notify-slack` reports success or failure (and wrapper publication status when applicable) to Slack `#general`, pinging the current oncall on failure.
11. Users can pick up the new toolchain with `baml toolchain update`.

## Nightly release

Nightly releases are numbered like `0.28.1-nightly.20261229.a` (next patch over `[release].canary_version`, Seattle date, and a daily letter suffix).

1. Around midnight Pacific time, [nightly-release.yml](../.github/workflows/nightly-release.yml) runs `tools/baml_nightly_select.py` to choose the newest green commit on `main`. If `main` has not moved since the last nightly (or a release run for that commit already succeeded or is in flight), it exits quietly without dispatching unless manually triggered with `force=true` (behind or diverged commits are always refused).
2. The dispatcher verifies the commit's existing `baml-language-source-<sha>` tag (created by CI), computes the nightly version via `scripts/baml-language-version plan --channel nightly`, and dispatches [release-baml-language.yml](../.github/workflows/release-baml-language.yml) for `nightly` with `-f version=<version>`.
3. `release-baml-language.yml` independently verifies the requested version in `plan`, builds and publishes all artifacts, and promotes `pkg.boundaryml.com/manifest/v1/nightly.json` once all gates succeed.
4. Users with `baml toolchain use nightly -g` can pick up the new release with `baml toolchain update`. This advances the active selector, so run it outside a project with a toolchain pin and with `BAML_TOOLCHAIN` unset to update the user default.

## Canary release

1. From the repository root, run `scripts/baml-language-version bump --patch` (or `--minor`, `--major`, or `set <version>`) to bump `[release].canary_version` in [release.toml](release.toml) and synchronize version metadata across the repository (`baml_language/crates/baml_version/src/lib.rs`, `baml_language/sdks/rust/bridge_native/Cargo.toml`, `baml_language/sdks/go/baml_go/version.go`, and `typescript2/app-vscode-ext/package.json`). Verify with `scripts/baml-language-version check`, then open and merge a PR into `main`.
2. Once post-merge CI (`CI - BAML Language` in [ci.yaml](../.github/workflows/ci.yaml)) passes on `main`, CI creates the immutable `baml-language-source-<sha>` tag, detects that `[release].canary_version` changed to an unreleased version, computes the release plan, and dispatches [release-baml-language.yml](../.github/workflows/release-baml-language.yml) for `canary`.
3. `release-baml-language.yml` builds and publishes all artifacts, then promotes `pkg.boundaryml.com/manifest/v1/canary.json` once all gates succeed.
4. Users with `baml toolchain use canary -g` can pick up the new release with `baml toolchain update`. This advances the active selector, so run it outside a project with a toolchain pin and with `BAML_TOOLCHAIN` unset to update the user default.

## What gets published

Canary and nightly releases ship the language toolchain and SDKs under the selected release version, with registry-specific version formatting computed by `scripts/baml-language-version`. Supported build targets are defined in [release/platforms.json](../release/platforms.json).

- **Toolchain**: `baml toolchain use 0.28.0 -g`
  - CLI (`baml-cli`), packaged per target in the `baml-language-<version>` GitHub release.
  - Native build support in each toolchain archive: runtime, compiler, and stdlib static archives (`lib/<target>/`), Linux musl cross-linking sysroot (`lib/<target>/sysroot/`), and the standalone Rust SDK (`rust/`). Before publishing, `verify-native-toolchain` installs the candidate with the official installer and checks, tests, runs, and builds `examples/rust_ext`; see [docs/native-toolchain.md](docs/native-toolchain.md).
  - `pkg.boundaryml.com` release manifests (`/manifest/v1/canary.json`, `/manifest/v1/nightly.json`, and `/manifest/v1/version/<version>.json`) plus `install.sh`, `install.ps1`, and `index.html`.
- **VS Code extension**: platform-independent `.vsix` packaged in the GitHub release and toolchain archives (`assets/baml-vscode.vsix`).
- **SDK runtimes**: Generated SDKs call the shared library that `baml build --shared` produces from the user's own project, so no engine library is published.
  - **Rust**: crates.io `baml_native`.
  - **Go**: `github.com/boundaryml/baml-go` and its `bamllib` submodule (`github.com/boundaryml/baml-go/bamllib`), pushed to [`github.com/BoundaryML/baml-go`](https://github.com/BoundaryML/baml-go) under new version tags (`<go_version>` and `bamllib/<go_version>`, macOS and Linux).
  - **Python and TypeScript**: nothing to publish. The generated code includes its runtime; TypeScript also needs `koffi` from npm.
- **Documentation**: generated developer reference published to `developer.boundaryml.com` and verified through the runtime reader and live SSR before advancing the documentation channel alias.

## BAML wrapper releases

The wrapper is the `baml` executable that installs, selects, and launches language toolchains. It is versioned independently in [wrapper/baml.toml](wrapper/baml.toml) (`[package].version`). There is no wrapper-only release dispatcher.

### Cutting a wrapper release

1. From the repository root, run `scripts/baml-wrapper-version bump --patch` (or `--minor` / `--major`) to bump `[package].version` in [wrapper/baml.toml](wrapper/baml.toml), then open and merge a PR into `main`. For a first wrapper release, talk to Paulo or Avery before changing that version, as the manifest notes.
2. A wrapper-only bump does not trigger an immediate canary release. The next language release containing the bump (canary or nightly) publishes the wrapper because its version differs from `pkg.boundaryml.com/manifest/v1/wrapper.json`. To trigger an immediate canary release with the wrapper, also run `scripts/baml-language-version bump --patch` in the PR.
3. When the wrapper version changed, `release-baml-language.yml` publishes:
   - Wrapper archives and `.sha256` checksums on a `baml-wrapper-<version>` GitHub release and tag for all 8 targets defined in [release/platforms.json](../release/platforms.json): `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, `x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl`, `x86_64-apple-darwin`, `aarch64-apple-darwin`, `x86_64-pc-windows-msvc`, and `aarch64-pc-windows-msvc`. All targets ship the `self-update` variant; all targets except Linux musl also ship `no-self-update`.
   - Updated wrapper download catalog at `pkg.boundaryml.com/manifest/v1/wrapper.json` (published during `publish-pkg-boundaryml-com`, before final language channel promotion).
   - Updated BoundaryML Homebrew tap (`BoundaryML/homebrew-tap`), tested with `brew audit --strict`, `brew install --build-from-source`, `brew test`, and `brew linkage --test` before pushing.
   - Updated AUR packages (`baml` built from source and `baml-bin` prebuilt binary).
   - A WinGet update PR for `BoundaryML.BAML` submitted via `komac`.
4. Follow the release workflow and any external package-manager PRs (WinGet and any Homebrew Core version-bump PR) through to completion.

The person arranging the wrapper release should monitor the workflow and package-manager follow-through, with the current oncall retaining responsibility for release failures. Users receive wrapper updates via `baml self update` (or `baml self-update`) for standalone installs, or through their package manager. A language release with no wrapper version change reuses the published wrapper. Normal CLI launches check `pkg.boundaryml.com/manifest/v1/wrapper.json` and print a terminal update notice even when an exact or local toolchain is selected. The Slack release notification includes the wrapper version, release link, and update instructions once both wrapper assets and `wrapper.json` have published (even if a later language-release gate fails); incomplete wrapper publication is reported without announcing availability.

### Wrapper builds and package-manager recipes

The published wrapper is the BAML implementation in `baml_language/wrapper/` (see [wrapper/README.md](wrapper/README.md)). [build2-baml-wrapper.reusable.yaml](../.github/workflows/build2-baml-wrapper.reusable.yaml) unpacks this release's toolchain artifacts, and `scripts/baml-pack-wrapper-release` invokes `baml_language/wrapper/build` using the unpacked Linux `baml-cli` (`baml-cli build`) to produce the canonical `baml-wrapper[-no-self-update]-<version>-<target>.{tar.gz,zip}` archives and validate Linux 64-bit ELF `PT_LOAD` segment layout. The `wrapper-baml` workflow artifact contains only those archives in a flat directory for the release, manifest, Homebrew, AUR, and WinGet jobs.

The AUR source package (`packaging/aur/baml/PKGBUILD`) builds `baml-cli` from the tagged source tarball and builds the wrapper via `python wrapper/build --no-self-update`, omitting embedded BCS telemetry credentials. Its generated `PKGBUILD` exports `BAML_GIT_SHA` set to the release commit so build fingerprints match without `.git` metadata. Both AUR recipes disable stripping (`options=('!strip')`); the source recipe also disables Arch's added LTO and debug flags (`'!lto' '!debug'`) because Cargo controls those settings and GCC LTO objects in bundled C libraries cannot be linked by Rust's LLVM linker.

### Embedded BCS telemetry credentials

Before running a release, ensure the `BAML_WRAPPER_BOUNDARY_API_KEY`, `BAML_WRAPPER_BCS_PROJECT`, and `BAML_WRAPPER_BCS_ENVIRONMENT` secrets are configured in the `infisical-github-baml-language-release` GitHub environment. Use an ordinary Boundary API key owned by the configured organization/project with exclusive ingestion write access to that single environment (and no query or other operation permissions).

- [wrapper/baml.toml](wrapper/baml.toml) selects the secret via `[telemetry.build]` `embed_telemetry_api_key_from_env_var = "BAML_WRAPPER_BOUNDARY_API_KEY"`.
- `baml_language/wrapper/build` writes the expected project and environment into `[boundary].project` and `[telemetry.build].embed_telemetry_env` in a temporary copy of the manifest before invoking `baml-cli build ... --embed-telemetry`.
- Telemetry embedding verifies credentials via a single read-only `POST /v1/auth/verify` request with `{"fullResponse":true}`, requires the complete `200 OK` JSON introspection response, checks owning organization/project and exclusive environment ingestion permissions, and embeds the exact API key unchanged without sending source or digests. Missing, empty, or invalid credentials, verification failures, or ownership/permission mismatches block publishing.
- Note: native `baml-cli build` currently rejects `--embed-telemetry` during CLI validation (`baml_language/crates/baml_cli/src/pack_command.rs`) until native telemetry embedding is re-enabled after the legacy VM removal.

## Dry runs

Dispatching [release-baml-language.yml](../.github/workflows/release-baml-language.yml) with `dry_run=true` runs the full build and verification pipeline without publishing to external registries or mutating live channels. In addition to `dry-run-artifacts` (which uploads `dry-run-release-files`, and uploads dry-run manifests under `pkg.boundaryml.com/dryrun/<run_id>/manifest/v1` on `main` runs), dry runs execute:

- **`dry-run-homebrew`** (`scripts/baml-test-homebrew-package`): installs the generated Homebrew formula from the exact local wrapper archives using a temporary keg-only formula/tap, runs `brew audit --strict`, `brew test`, and `brew linkage --test`, then cleans up. The formula's test block uses a local executable CLI fixture via `BAML_TOOLCHAIN` because `baml --version` delegates to the active CLI and package tests should not download a language toolchain.
- **`dry-run-aur`** (`scripts/baml-test-aur-package`): inside an `archlinux:base-devel` container, compares both `baml` and `baml-bin` `.SRCINFO` files against `makepkg --printsrcinfo`, builds and installs `baml-bin`, verifies `/usr/bin/baml` matches the release archive byte for byte, and smoke-tests the wrapper.
- **`dry-run-developer-docs`**: runs `validate-snippets.ts` and `populate-generated-content.ts --dry-run` against the run's freshly built wrapper and toolchain.
