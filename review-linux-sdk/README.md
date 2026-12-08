# Native SDK suites on Linux x86-64

Linux copies of the harnesses the SDK owners ran on the Mac, with the Mac's paths,
BSD tool flags (`stat -f`, `sed -i ""`), the arm64 `prune-bin` and the `.dylib`
names taken out. Everything runs from this checkout; host toolchains live in
`$LINUX_SDK` (default `~/perfq-scratch/linux-sdk`).

    ./setup.sh              # Python 3.10 venv, node_modules, Go modules (once per machine)
    ./e2e.sh [suite...]     # build + cargo tests: unit rust_codegen rust_run go pyts
    ./build.sh              # build only (CLI, std archives, boundary library)
    ./pyts/fixtures.sh      # function_calls + type_shapes, Python and TypeScript
    ./go/fixtures.sh        # function_calls + type_shapes, Go, purego and cgo, per test
    ./go/native_go_modes.sh # after `e2e.sh go`: native_go per test in purego, cgo, race, race+cgo; bamllib in the same four
    ./rust/fixtures.sh      # function_calls + type_shapes, Rust (library from fixtures/<fx>_stack2)

- `mac-results/`: the owners' last Mac per-test results, for the comparison.
- `linux-results/`: written by the fixture scripts.
- Every script that loads a packed library sets `ulimit -c 0` and has a time limit.
