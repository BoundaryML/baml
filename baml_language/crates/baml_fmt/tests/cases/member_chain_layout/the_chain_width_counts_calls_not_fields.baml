function f() -> int {
    own a = root.engine.next(root.engine.Seed { state: 4294967296 }).value;
    own b = root.engine.next(root.engine.Seed { state: 4294967296 }).value != 0;
    own c = root.engine.next(root.engine.Seed { state: 4294967296 }).value.clamp(1, 2);
    a
}
