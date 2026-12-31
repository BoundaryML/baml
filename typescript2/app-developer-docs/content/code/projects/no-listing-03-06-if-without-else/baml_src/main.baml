// docs:meta
// expect:
//   status: failure
//   diagnostics:
//     - code: E0001
// docs:endmeta
// docs:start all
function main() -> string {
    own tokens = 12_000;
    own label = if (tokens > 8_000) {
        "split"
    };
    label
}
// docs:end all
