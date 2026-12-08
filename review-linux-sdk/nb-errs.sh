#!/bin/bash
cd "$(dirname "$0")/../baml_language"
mkdir -p ../review-linux-sdk/out
cargo check --keep-going --message-format short --tests -p bex2_boundary --features library -p bex2_scheduler -p bex2_runtime -p baml_cranelift > ../review-linux-sdk/out/errs.txt 2>&1
cargo check -p bex2_boundary --features library > ../review-linux-sdk/out/errs-long.txt 2>&1
grep -c "error\[" ../review-linux-sdk/out/errs.txt; true
