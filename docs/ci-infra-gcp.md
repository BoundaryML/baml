# GCP Container Cache for Release CI

The BAML Language release pipeline pulls its `rust-cross` Linux GNU build images through a public Google Artifact Registry remote repository. GitHub-hosted runners need no Google credentials, OIDC step, registry password, or Docker login, including for job-level `container:` images pulled before steps run. Administrative changes require an authorized Google identity.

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
| `rust-cross/manylinux_2_28-cross:aarch64` | GNU ARM64 toolchain | `toolchain.container` in [platforms.json](../release/platforms.json) |
| `rust-cross/manylinux2014-cross:x86_64` | GNU x86_64 toolchain | `toolchain.cross_image` in [platforms.json](../release/platforms.json) |

### How Workflows Consume These Images

- **Orchestrator**: [release-baml-language.yml](../.github/workflows/release-baml-language.yml) computes the toolchain build matrix from [platforms.json](../release/platforms.json) and dispatches the reusable build workflows.
- **Toolchain**: [build2-toolchain.reusable.yaml](../.github/workflows/build2-toolchain.reusable.yaml) builds `baml-cli` and the native runtime/stdlib archives ([baml-native-toolchain](../scripts/baml-native-toolchain)):
  - `aarch64-unknown-linux-gnu` runs natively on `ubuntu-24.04-arm` inside the job-level `container:` (`toolchain.container`), using the ARM64 variant of the multi-arch `manylinux_2_28-cross:aarch64` manifest.
  - `x86_64-unknown-linux-gnu` runs on `ubuntu-latest` via `cross` (`0.2.5`, pinned in [mise.toml](../mise.toml)) using `toolchain.cross_image` written to a temporary `CROSS_CONFIG` (`$RUNNER_TEMP/baml-toolchain-cross.toml`), which overrides `cross`'s implicit GHCR defaults via [`[target.<triple>].image`](https://github.com/cross-rs/cross/wiki/Configuration#targettargetimage).
- **Wrapper**: [build2-baml-wrapper.reusable.yaml](../.github/workflows/build2-baml-wrapper.reusable.yaml) packs all wrapper archives on `ubuntu-latest` via [baml-pack-wrapper-release](../scripts/baml-pack-wrapper-release) using the `baml-cli` binary already built by the `x86_64-unknown-linux-gnu` toolchain job; it does not pull containers or invoke `cross` directly. ([platforms.json](../release/platforms.json) still retains `wrapper.cross_image` entries pointing to the cached `manylinux_2_28-cross:aarch64` and `manylinux2014-cross:x86_64` images because [baml_release_platforms.py](../scripts/baml_release_platforms.py) validates that field for GNU targets.)

### Out of Scope

This cache changes image delivery only; image tags, entrypoints, mounts, runners, compilers, native-ARM vs. cross-compilation choices, and artifact policies are unchanged.

Non-GHCR container images used elsewhere in CI are outside this cache—for example `archlinux:base-devel` in [release-baml-language.yml](../.github/workflows/release-baml-language.yml), `postgres:17-alpine` in [developer-docs.yml](../.github/workflows/developer-docs.yml), and `docker://rhysd/actionlint:1.7.12` in [github-actions-ci.yml](../.github/workflows/github-actions-ci.yml). This setup does not eliminate every repository dependency on GHCR or GitHub.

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
