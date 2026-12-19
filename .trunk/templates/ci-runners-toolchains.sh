#!/usr/bin/env bash
set -euo pipefail
: "${MISE_DATA_DIR:?the template env must set MISE_DATA_DIR}"

SRC=/home/runner/work/baml/baml
cd "${SRC}/baml_language"

retry() {
	local attempt
	for attempt in 1 2 3; do
		if timeout 300 "$@"; then
			return 0
		fi
		echo "attempt ${attempt} of 3 failed: $*" >&2
		sleep 10
	done
	return 1
}

fetch_verified() {
	local url=$1 sha256=$2 dest=$3
	retry curl -fsSL --retry 3 -o "${dest}" "${url}"
	echo "${sha256}  ${dest}" | sha256sum -c --quiet -
}

rustup show
toolchain=$(rustup show active-toolchain)
rustup default "${toolchain%% *}"
retry rustup target add x86_64-unknown-linux-musl wasm32-unknown-unknown
retry rustup toolchain install 1.97.1 --profile minimal --component rustc-dev
sudo DEBIAN_FRONTEND=noninteractive apt-get update
sudo DEBIAN_FRONTEND=noninteractive apt-get install -y musl-tools

MISE_VERSION=2026.11.6
MISE_SHA256=d6ebb6f5601bdf5a8d1d56028b24fe575f45075b989941ccc920f95161c5fa28
CARGO_BINSTALL_VERSION=1.26.1
CARGO_BINSTALL_SHA256=43d379fef8cb450961a14ff113e7bce7b5e1e52db709c776d186f928d8a20a40
downloads=$(mktemp -d)
fetch_verified "https://github.com/jdx/mise/releases/download/v${MISE_VERSION}/mise-v${MISE_VERSION}-linux-x64.tar.gz" \
	"${MISE_SHA256}" "${downloads}/mise.tar.gz"
fetch_verified "https://github.com/cargo-bins/cargo-binstall/releases/download/v${CARGO_BINSTALL_VERSION}/cargo-binstall-x86_64-unknown-linux-musl.tgz" \
	"${CARGO_BINSTALL_SHA256}" "${downloads}/cargo-binstall.tgz"
mkdir -p "${MISE_DATA_DIR}/bin"
tar -xzf "${downloads}/mise.tar.gz" -C "${downloads}" mise/bin/mise
install -m 0755 "${downloads}/mise/bin/mise" "${MISE_DATA_DIR}/bin/mise"
tar -xzf "${downloads}/cargo-binstall.tgz" -C "${MISE_DATA_DIR}/bin" cargo-binstall
rm -rf "${downloads}"
export PATH="${MISE_DATA_DIR}/bin:${PATH}" MISE_YES=1 MISE_TRUSTED_CONFIG_PATHS="${SRC}"

(
	cd "${SRC}"
	mise install
)

cargo fetch
