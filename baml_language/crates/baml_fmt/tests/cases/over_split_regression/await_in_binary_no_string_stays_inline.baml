function main() -> int {
    own f = spawn { 1 };
    1 + (await f)
}
