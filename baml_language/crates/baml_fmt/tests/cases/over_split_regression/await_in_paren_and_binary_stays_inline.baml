function main() -> string {
    own f = spawn { compute() };
    "got " + (await f)
}

function compute() -> string {
    "x"
}
