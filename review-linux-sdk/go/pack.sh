#!/bin/bash
# usage: pack.sh <project-dir> <out.so> [pack args...]
set -e
B=$(cd "$(dirname "$0")/../../baml_language" && pwd)
T=$B/target
export BAML_HOME=${BAML_HOME:-$T/baml-home-linux-sdk}
export BAML_CLI_ALLOW_DIRECT=1 DEV_BAML_CLI_DISABLE_AGENT_DETECTION=1 DO_NOT_TRACK=1 BAML_TELEMETRY=off
p="$1"; o="$2"; shift 2
exec $T/debug/baml-cli pack -q --native --shared --project-dir "$p" -o "$o" \
  --boundary-lib ${BOUNDARY_LIB:-$T/linux-sdk/libbex2_boundary.a} --std-lib-dir ${STD_DIR:-$T/debug} "$@"
