test "hash compiler accepts recursive data, generic fields, and universal types" {
    root.compiler.AssertCompiles({
        "data.baml": `
            enum Color { Red Blue }
            class Node { value: int, next: Node? }
            class Box<T> { value: T }
            type Tree = int | Tree[]
            function require_equals<T extends baml.ops.Equals>(value: T, state: baml.hash.Hasher) -> void throws never {
                value.hash(state)
            }
            function unbounded<T>(value: Box<T>, state: baml.hash.Hasher) -> void throws never {
                value.hash(state);
                require_equals(value, state)
            }
            function data(node: Node, tree: Tree, color: Color, state: baml.hash.Hasher) -> void throws never {
                node.hash(state);
                tree.hash(state);
                color.hash(state);
                require_equals(node, state);
                require_equals(tree, state);
                require_equals([1, 2], state);
                let values: map<string, int> = { "a": 1 };
                values.hash(state)
            }
        `,
    })
}

test "hash compiler accepts method references and rejects bare inherent hash" {
    root.compiler.AssertCompiles({
        "references.baml": `
            class Point { x: int }
            function references(value: Point, state: baml.hash.Hasher) -> void throws never {
                let member = value.hash;
                member(state);
                let qualified: (Point, baml.hash.Hasher) -> void throws never = Point.hash;
                qualified(value, state);
                baml.ops.Equals.hash(value, state);
            }
        `,
    });
    root.compiler.AssertHasCode({
        "inherent_hash.baml": `
            class Inherent {
                function hash(self) -> int throws never { 42 }
            }
        `,
    }, "E0199");
}

test "hash compiler accepts explicit Equals providing both eq and hash" {
    root.compiler.AssertCompiles({
        "explicit.baml": `
            class Structural {
                value: int,
            }
            class Custom {
                value: unknown,
                implements baml.ops.Equals {
                    function eq(self, other: Custom) -> bool throws never { true }
                    function hash(self, state: baml.hash.Hasher) -> void throws never {
                        0.hash(state)
                    }
                }
            }
            function use_hash(a: Structural, b: Custom, state: baml.hash.Hasher) -> void throws never {
                a.hash(state);
                b.hash(state)
            }
        `,
    })
}

test "hash compiler accepts opaque, callable, type, generic, and rust_type fields" {
    for (borrow field_type in ["unknown", "(int) -> int throws never", "reflect.Type", "T", "baml.regex.Regex", "baml.sync.Semaphore"]) {
        root.compiler.AssertCompiles({
            "universal.baml": `
                class Box<T> { value: ${field_type} }
                function good<T>(value: Box<T>, state: baml.hash.Hasher) -> void throws never {
                    value.hash(state)
                }
            `,
        })
    }
}

test "hash compiler rejects custom Equals missing hash or missing eq (all-or-nothing)" {
    root.compiler.AssertHasMessage({
        "missing_hash.baml": `
            class EqOnly {
                value: int,
                implements baml.ops.Equals {
                    function eq(self, other: EqOnly) -> bool throws never { self.value == other.value }
                }
            }
        `,
    }, "hash");
    root.compiler.AssertHasMessage({
        "missing_eq.baml": `
            class HashOnly {
                value: int,
                implements baml.ops.Equals {
                    function hash(self, state: baml.hash.Hasher) -> void throws never {
                        self.value.hash(state)
                    }
                }
            }
        `,
    }, "eq");
    root.compiler.AssertHasMessage({
        "empty_equals.baml": `
            class EmptyEq {
                value: int,
                implements baml.ops.Equals {}
            }
        `,
    }, "hash");
}

test "hash compiler accepts types from mounted packages universally" {
    own dependency = root.compiler.CompileFixturePackage({
        "models.baml": `
            class Structural {
                value: int,
            }
            class Custom {
                value: int,
                implements baml.ops.Equals {
                    function eq(self, other: Custom) -> bool throws never { self.value == other.value }
                    function hash(self, state: baml.hash.Hasher) -> void throws never {
                        self.value.hash(state)
                    }
                }
            }
        `,
    });
    root.compiler.AssertCompiles({
        "accepted.baml": `
            function good(a: dep.Structural, b: dep.Custom, state: baml.hash.Hasher) -> void throws never {
                a.hash(state);
                b.hash(state)
            }
        `,
    }, packages = { "dep": dependency })
}

test "hash compiler accepts rust_type classes without an explicit impl" {
    root.compiler.AssertCompiles({
        "direct.baml": `
            function good(value: baml.regex.Regex, state: baml.hash.Hasher) -> void throws never {
                value.hash(state)
            }
        `,
    })
}
