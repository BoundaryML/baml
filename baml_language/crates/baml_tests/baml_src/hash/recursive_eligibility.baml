function cycle_equals_source() -> string {
    `
        class CycleNode { child: CycleBox<CycleNode>? }
        class CycleBox<T> { value: T }
        implement<T extends baml.ops.Equals> baml.ops.Equals for CycleBox<T> {
            function eq(self, other: Self) -> bool throws never { true }
            function hash(self, state: baml.hash.Hasher) -> void throws never { 0.hash(state) }
        }
    `
}

function conditional_equals_source() -> string {
    `
        interface Marker {}
        class Box<T> { value: T }
        implement<T extends Marker> baml.ops.Equals for Box<T> {
            function eq(self, other: Self) -> bool throws never { true }
            function hash(self, state: baml.hash.Hasher) -> void throws never { 0.hash(state) }
        }
    `
}

function specialized_equals_source() -> string {
    `
        class Box<T> { value: T }
        implement baml.ops.Equals for Box<string> {
            function eq(self, other: Self) -> bool throws never { true }
            function hash(self, state: baml.hash.Hasher) -> void throws never { 0.hash(state) }
        }
    `
}

test "recursive conditional Equals membership succeeds universally" {
    let package = reflect.Package.compile({
        "main.baml": cycle_equals_source() + `
            function run() -> bool {
                let value: unknown = CycleNode { child: null };
                value is baml.ops.Equals
            }
        `,
    });
    let run = package.get_function<() -> bool>("root.run");
    assert.equal(run(), true)
}

test "recursive conditional Equals compiles with hash and Equals bounds" {
    root.compiler.AssertCompiles({
        "main.baml": cycle_equals_source() + `
            function accept<T extends baml.ops.Equals>(value: T) -> void {}
            function run(value: CycleNode) -> void {
                value.hash(baml.hash.DefaultHasher.new());
                accept(value)
            }
        `,
    })
}

test "conditional Equals falls back to universal structural default for non-matching instantiations" {
    root.compiler.AssertCompiles({
        "main.baml": conditional_equals_source() + `
            function run_int(value: Box<int>) -> void {
                value.hash(baml.hash.DefaultHasher.new())
            }
            function run_generic<T>(value: Box<T>) -> void {
                value.hash(baml.hash.DefaultHasher.new())
            }
        `,
    })
}

test "specialized Equals allows both disjoint closed and symbolic hash calls" {
    root.compiler.AssertCompiles({
        "main.baml": specialized_equals_source() + `
            function run_int(value: Box<int>) -> void {
                value.hash(baml.hash.DefaultHasher.new())
            }
            function run_generic<T>(value: Box<T>) -> void {
                value.hash(baml.hash.DefaultHasher.new())
            }
        `,
    })
}

test "ordinary recursive classes and aliases retain Equals and hash" {
    let source = `
        class Node { child: NodeAlias? }
        type NodeAlias = Node
        function accept<T extends baml.ops.Equals>(value: T, state: baml.hash.Hasher) -> void {
            value.hash(state)
        }
        function run() -> bool {
            let value: NodeAlias = Node { child: Node { child: null } };
            let state = baml.hash.DefaultHasher.new();
            accept(value, state)
            let expected = baml.hash.DefaultHasher.new();
            value.hash(expected)
            let erased: unknown = value;
            (erased is baml.ops.Equals) && state.finish() == expected.finish()
        }
    `;
    root.compiler.AssertCompiles({ "main.baml": source })
    let package = reflect.Package.compile({ "main.baml": source });
    let run = package.get_function<() -> bool>("root.run");
    assert.is_true(run())
}
