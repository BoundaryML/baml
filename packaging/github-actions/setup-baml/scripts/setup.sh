#!/usr/bin/env bash
set -euo pipefail

readonly installer_url="https://pkg.boundaryml.com/install.sh"
# Later steps get the official manifest source explicitly: wrapper 0.3 rejects an
# empty BAML_MANIFEST_BASE_URL instead of treating it as unset.
readonly manifest_base_url="https://pkg.boundaryml.com/manifest/v1"
readonly helper="${GITHUB_ACTION_PATH}/lib/wrapper-output.mjs"
readonly bin_dir="${BAML_HOME}/bin"
readonly wrapper="${bin_dir}/baml"

unset BAML_MANIFEST_BASE_URL || true
unset BAML_TOOLCHAIN || true

tmp_dir="$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/setup-baml.XXXXXX")"
trap 'rm -rf "$tmp_dir"' EXIT
installer="${tmp_dir}/install.sh"

curl --proto '=https' --tlsv1.2 --retry 3 --retry-connrefused --fail --silent --show-error --location "$installer_url" --output "$installer"
sh "$installer" --wrapper-only --no-modify-path --yes

requested="${INPUT_TOOLCHAIN:-}"
version_override=""
if [[ -n "$requested" ]]; then
  selector="$(printf '%s' "$requested" | node "$helper" validate-selector)"
  version_override="$selector"
  export BAML_TOOLCHAIN="$version_override"
else
  list_output="$("$wrapper" toolchain list)"
  printf '%s\n' "$list_output"
  selector="$(printf '%s' "$list_output" | node "$helper" selector)"
fi

"$wrapper" toolchain use --global "$selector"
version_output="$("$wrapper" --version)"
printf '%s\n' "$version_output"
version="$(printf '%s' "$version_output" | node "$helper" version)"
toolchain_path="${BAML_HOME}/toolchains/${version}/bin/baml-cli"

if [[ ! -x "$wrapper" || ! -x "$toolchain_path" ]]; then
  echo "setup-baml: wrapper or resolved toolchain binary is missing or not executable" >&2
  exit 1
fi

printf '%s\n' "$bin_dir" >> "$GITHUB_PATH"
{
  printf 'BAML_HOME=%s\n' "$BAML_HOME"
  printf 'BAML_TOOLCHAIN=%s\n' "$version_override"
  printf 'BAML_MANIFEST_BASE_URL=%s\n' "$manifest_base_url"
} >> "$GITHUB_ENV"
{
  printf 'version=%s\n' "$version"
  printf 'path=%s\n' "$wrapper"
  printf 'toolchain-path=%s\n' "$toolchain_path"
} >> "$GITHUB_OUTPUT"

project="${INPUT_PROJECT:-.}"
rust_profile_input="${INPUT_RUST_PROFILE:-}"
if [[ -n "$rust_profile_input" ]]; then
  rust_profile_input="$(printf '%s' "$rust_profile_input" | node "$helper" validate-rust-profile)"
fi

if [[ "${INPUT_CACHE_RUST:-true}" != "false" ]]; then
  rust_args=(--project-dir "$project" __rust-info)
  if [[ -n "$rust_profile_input" ]]; then
    rust_args+=(--rust-profile "$rust_profile_input")
  fi
  if rust_json="$("$wrapper" "${rust_args[@]}" 2>/dev/null)"; then
    printf '%s' "$rust_json" | node "$helper" rust-info >> "$GITHUB_OUTPUT"
  else
    {
      printf 'needs-rust=false\n'
      printf 'rust-version=\n'
      printf 'rust-profile=%s\n' "${rust_profile_input:-release}"
      printf 'rust-target-dir=\n'
      printf 'rust-lockfile-hash=unlocked\n'
    } >> "$GITHUB_OUTPUT"
  fi
else
  {
    printf 'needs-rust=false\n'
    printf 'rust-version=\n'
    printf 'rust-profile=%s\n' "${rust_profile_input:-release}"
    printf 'rust-target-dir=\n'
    printf 'rust-lockfile-hash=unlocked\n'
  } >> "$GITHUB_OUTPUT"
fi
