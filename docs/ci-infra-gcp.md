# GCP Container Cache for Release CI

The BAML Language release pipeline pulls its `rust-cross` and `cross-rs` Linux build images through a public Google Artifact Registry remote repository. GitHub-hosted runners need no Google credentials, OIDC step, registry password, or Docker login, including for job-level `container:` images pulled before steps run. Administrative changes require an authorized Google identity.

This is a pull-through cache, not a separate image build pipeline: Google fetches public images from GHCR on demand and serves cached content. Cache misses still depend on GHCR. See Google's [remote repository overview](https://docs.cloud.google.com/artifact-registry/docs/repositories/remote-overview) and [public repository access](https://docs.cloud.google.com/artifact-registry/docs/access-control#configuring_public_access_to_a_repository).

## Provisioned Resource

| Setting | Value |
| --- | --- |
| Project | `baml-infra` |
| Project number | `964166623930` |
| Location | `us-central1` |
| Repository | `ghcr-cache` |
| Format / mode | `DOCKER` / `REMOTE_REPOSITORY` |
| Upstream | `https://ghcr.io` |
| Pull prefix | `us-central1-docker.pkg.dev/baml-infra/ghcr-cache` |
| Repository IAM | `allUsers` has `roles/artifactregistry.reader` |
| Upstream credentials | None; only public GHCR images are intended |
| Encryption | Google-managed key |
| Cleanup policies | None configured |
| Vulnerability scanning | Disabled; `containerscanning.googleapis.com` is not enabled |

The repository was created manually on September 4, 2026; there is no Terraform, CDK, or other IaC state. BoundaryML's `baml-infra` project administrators own IAM, billing, quotas, and cache availability, while image contents remain maintained by the upstream projects. [Open the repository in Cloud Console](https://console.cloud.google.com/artifacts/docker/baml-infra/us-central1/ghcr-cache?project=baml-infra).

## Image Routing and Scope

Replace only the registry prefix, keeping the upstream owner, repository, and tag:

```text
ghcr.io/<owner>/<image>:<tag>
  -> us-central1-docker.pkg.dev/baml-infra/ghcr-cache/<owner>/<image>:<tag>
```

Image references use upstream tags without digest pins so builds receive upstream tag updates through the cache. Tag refreshes follow Artifact Registry's caching behavior and are not guaranteed to reflect an upstream push immediately.

| Upstream `repository:tag` | Release consumers | Where configured |
| --- | --- | --- |
| `rust-cross/manylinux_2_28-cross:aarch64` | GNU ARM64 toolchain, Node.js SDK | `toolchain.container` in [platforms.json](../release/platforms.json); hardcoded `container` in [build2-nodejs-sdk.reusable.yaml](../.github/workflows/build2-nodejs-sdk.reusable.yaml) |
| `rust-cross/manylinux2014-cross:x86_64` | GNU x86_64 toolchain | `toolchain.cross_image` in [platforms.json](../release/platforms.json) |
| `rust-cross/rust-musl-cross:aarch64-musl` | ARM64 Python musl wheel | `python.container` in [platforms.json](../release/platforms.json), forwarded by [build2-python-sdk.reusable.yaml](../.github/workflows/build2-python-sdk.reusable.yaml) |
| `rust-cross/rust-musl-cross:x86_64-musl` | x86_64 Python musl wheel | `python.container` in [platforms.json](../release/platforms.json), forwarded by [build2-python-sdk.reusable.yaml](../.github/workflows/build2-python-sdk.reusable.yaml) |
| `cross-rs/aarch64-unknown-linux-gnu:0.2.5` | ARM64 CFFI (`bridge_cffi`) | [Cross.toml](../baml_language/Cross.toml) |
| `cross-rs/x86_64-unknown-linux-gnu:0.2.5` | x86_64 CFFI (`bridge_cffi`) | [Cross.toml](../baml_language/Cross.toml) |
| `cross-rs/aarch64-unknown-linux-musl:0.2.5` | ARM64 CFFI and Java musl (`bridge_java`) | [Cross.toml](../baml_language/Cross.toml) |
| `cross-rs/x86_64-unknown-linux-musl:0.2.5` | x86_64 CFFI and Java musl (`bridge_java`) | [Cross.toml](../baml_language/Cross.toml) |

### How Workflows Consume These Images

- **Orchestrator**: [release-baml-language.yml](../.github/workflows/release-baml-language.yml) computes the toolchain build matrix from [platforms.json](../release/platforms.json) and dispatches the reusable build workflows.
- **Toolchain**: [build2-toolchain.reusable.yaml](../.github/workflows/build2-toolchain.reusable.yaml) runs `aarch64-unknown-linux-gnu` natively on `ubuntu-24.04-arm` inside `toolchain.container`, and builds `x86_64-unknown-linux-gnu` via `cross` using `toolchain.cross_image`. For `cross_image` targets, it writes a temporary `CROSS_CONFIG` that takes precedence over `baml_language/Cross.toml`.
- **Wrapper**: [build2-baml-wrapper.reusable.yaml](../.github/workflows/build2-baml-wrapper.reusable.yaml) packs the BAML wrapper on `ubuntu-latest` via [baml-pack-wrapper-release](../scripts/baml-pack-wrapper-release) using the `baml-cli` and `baml-pack-host` binaries already built by the toolchain job; it does not pull containers or invoke `cross` directly. ([platforms.json](../release/platforms.json) still retains `wrapper.cross_image` entries pointing to the cached `manylinux_2_28-cross:aarch64` and `manylinux2014-cross:x86_64` images because [baml_release_platforms.py](../scripts/baml_release_platforms.py) validates that field for GNU targets.)
- **Node.js SDK**: [build2-nodejs-sdk.reusable.yaml](../.github/workflows/build2-nodejs-sdk.reusable.yaml) runs `aarch64-unknown-linux-gnu` natively on `ubuntu-24.04-arm` inside the cached `manylinux_2_28-cross:aarch64` job container.
- **Python SDK**: [build2-python-sdk.reusable.yaml](../.github/workflows/build2-python-sdk.reusable.yaml) forwards `python.container` from [platforms.json](../release/platforms.json) to `PyO3/maturin-action@v1` for musl wheel builds. This explicit override is required because [maturin-action](https://github.com/PyO3/maturin-action#inputs) otherwise constructs its own `ghcr.io` musl image reference. Python keeps `musllinux_1_1`, its GNU manylinux targets (`2_17` for x86_64, `2_24` for aarch64), and its Python 3.10 `abi3` floor.
- **CFFI & Java SDK**: [build2-bridge-cffi.reusable.yaml](../.github/workflows/build2-bridge-cffi.reusable.yaml) (all four Linux targets) and [build2-java-sdk.reusable.yaml](../.github/workflows/build2-java-sdk.reusable.yaml) (the two Linux musl targets) run `cross` (`0.2.5`, pinned in [mise.toml](../mise.toml)) with `working-directory: baml_language`. They pick up [baml_language/Cross.toml](../baml_language/Cross.toml), whose `[target.<triple>].image` overrides bypass `cross` 0.2.5's implicit `ghcr.io/cross-rs/...` defaults while preserving `passthrough` environment variables (`BAML_GIT_SHA`, `RUSTFLAGS`, `CFLAGS`, `CXXFLAGS`). Local `cross` builds from `baml_language` use the same cache.

Because both `maturin-action` and `cross` construct implicit GHCR image references when overrides are absent, merely replacing literal `ghcr.io` strings in workflow YAML is not sufficient to route builds through this cache.

### Out of Scope

This cache changes image delivery only; image tags, entrypoints, runners, compilers, native-ARM vs. cross-compilation choices, and artifact policies are unchanged. (`rust-cross` manifests expose both Linux `amd64` and `arm64` host variants; `cross-rs` 0.2.5 uses `amd64` hosts even when targeting `aarch64`.)

Other container images are intentionally outside this cache:

- Non-GHCR images such as `alpine:3.21` ([verify-cpp-sdk.reusable.yaml](../.github/workflows/verify-cpp-sdk.reusable.yaml)), `mcr.microsoft.com/dotnet/sdk` ([verify-csharp-product-slice.reusable.yaml](../.github/workflows/verify-csharp-product-slice.reusable.yaml)), `archlinux:base-devel` ([release-baml-language.yml](../.github/workflows/release-baml-language.yml)), Quay manylinux images used by `maturin-action` for GNU Python wheels, and Docker Hub images.
- `pypa/gh-action-pypi-publish@release/v1` in [release-baml-language.yml](../.github/workflows/release-baml-language.yml) (which pulls `ghcr.io/pypa/gh-action-pypi-publish`).

This setup does not eliminate every repository dependency on GHCR or GitHub.

## Administrative Setup and Inspection

These are the commands used to provision the existing repository, not commands CI should run. Do not delete or recreate a working repository just to refresh this setup. See Google's [`gcloud artifacts repositories create` reference](https://docs.cloud.google.com/sdk/gcloud/reference/artifacts/repositories/create).

```sh
gcloud auth login
gcloud config set project baml-infra
gcloud auth list --filter=status:ACTIVE --format='value(account)'
gcloud config get-value project
gcloud billing projects describe baml-infra

gcloud services enable artifactregistry.googleapis.com --project=baml-infra
gcloud artifacts repositories create ghcr-cache \
  --project=baml-infra --location=us-central1 \
  --repository-format=docker --mode=remote-repository \
  --remote-docker-repo=https://ghcr.io \
  --description='Public GHCR pull-through cache for BAML release build images'
gcloud artifacts repositories add-iam-policy-binding ghcr-cache \
  --project=baml-infra --location=us-central1 \
  --member=allUsers --role=roles/artifactregistry.reader
```

Provisioning requires active billing on `baml-infra`, permission to enable Artifact Registry and create repositories, permission to set repository IAM, and organization policies allowing `us-central1` and public `allUsers` IAM bindings. No GitHub or upstream secret is configured.

Inspect the live repository without modifying it:

```sh
gcloud artifacts repositories describe ghcr-cache \
  --project=baml-infra --location=us-central1 --format=json
gcloud artifacts repositories get-iam-policy ghcr-cache \
  --project=baml-infra --location=us-central1 --format=json
gcloud artifacts docker images list \
  us-central1-docker.pkg.dev/baml-infra/ghcr-cache --include-tags
```
