#!/bin/bash
# Generates the Go SDK of a whole fixture, stages its tests in a module, prunes
# what does not compile. usage: fx.sh <fixture>   env: SP (work dir), MODE (purego|cgo)
set -euo pipefail
H=$(cd "$(dirname "$0")" && pwd)
B=$(cd "$H/../../baml_language" && pwd)
export BAML_HOME=${BAML_HOME:-$B/target/baml-home-linux-sdk}
export BAML_CLI_ALLOW_DIRECT=1 DEV_BAML_CLI_DISABLE_AGENT_DETECTION=1 DO_NOT_TRACK=1 BAML_TELEMETRY=off
export GOTOOLCHAIN=local GOFLAGS=-mod=mod
name=$1; shift
full=$SP/full/$name; tests=$B/sdk_tests/crates/go/$name/customizable; mod=$SP/e2e/$name; out=$SP/results/${MODE:-purego}
mkdir -p $out
rm -rf $full; mkdir -p $full; cp -R $B/sdk_tests/fixtures/$name/baml_src $full/baml_src
cat > $full/baml.toml <<TOML
[package]
name = "reduced"

[generator.go]
output_type = "go"
naming_convention = "language"
sdk_import_path = "baml.local/sdk/baml_sdk"
backend = "native"
output_dir = "gen"
TOML
$B/target/debug/baml-cli generate --project-dir $full --show-all-skips > $out/$name-generate.txt 2>&1 || { cat $out/$name-generate.txt; exit 1; }
rm -rf $mod; mkdir -p $mod
cp $tests/*.go $mod/
[ -d $tests/roundtrip_tests ] && cp -R $tests/roundtrip_tests $mod/ || true
cp -R $full/gen/baml_sdk $mod/baml_sdk
cat > $mod/go.mod <<MOD
module baml.local/sdk

go 1.25.0

require (
	github.com/boundaryml/baml-go v0.0.0
	github.com/boundaryml/baml-go/bamllib v0.0.0
	github.com/ebitengine/purego v0.11.3 // indirect
	google.golang.org/protobuf v1.36.6 // indirect
)

replace github.com/boundaryml/baml-go => $B/sdks/go/baml_go

replace github.com/boundaryml/baml-go/bamllib => $B/sdks/go/baml_go/bamllib
MOD
cat $B/sdks/go/baml_go/go.sum $B/sdks/go/baml_go/bamllib/go.sum > $mod/go.sum
(cd $mod && go build ./baml_sdk/... ) || { echo "GENERATED PACKAGE DOES NOT BUILD"; exit 2; }
for f in $mod/*.go; do
  for imp in $(grep -o '"baml.local/sdk/baml_sdk/[a-z_/]*"' $f | tr -d '"' | sort -u || true); do
    [ -d $mod/${imp#baml.local/sdk/} ] || perl -ni -e "print unless m#\"\Q$imp\E\"#" $f
  done
done
$SP/prune-bin $mod $out/$name-pruned.tsv
