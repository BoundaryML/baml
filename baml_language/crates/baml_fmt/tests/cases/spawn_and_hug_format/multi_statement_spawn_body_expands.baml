function f() -> int {
    own a = spawn { own x = 1; x + 1 };
    await a
}
