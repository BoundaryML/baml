test "to_string fallback preserves receiver diagnostics" {
    root.compiler.AssertHasMessage(
        { "main.baml": `
            function takes_int(n: int) -> int { n }
            function main() -> string {
                takes_int("not an int").to_string()
            }
        ` },
        "mismatched types",
    )
}

test "nullable array index is rejected before runtime" {
    root.compiler.AssertHasMessage(
        { "main.baml": `
            function main() -> string {
                let arr = ["a", "b", "c"];
                let idx: int? = null;
                arr[idx]
            }
        ` },
        "mismatched types: expected `int`, found `int | null`",
    )
}

test "string normalization rejects unknown forms" {
    root.compiler.AssertHasMessage(
        { "public.baml": `
            function main() -> string { "abc".normalize("NFX") }
        ` },
        "mismatched types",
    );
    root.compiler.AssertHasMessage(
        { "internal.baml": `
            function main() -> string { "abc"._normalize("NFX") }
        ` },
        "mismatched types",
    )
}

test "integer literals in the 64-bit range are accepted" {
    root.compiler.AssertCompiles({ "edges.baml": `
        function above_inline() -> int { 4611686018427387904 }
        function max() -> int { 9223372036854775807 }
        function min() -> int { -9223372036854775808 }
        function below_inline() -> int { -5000000000000000000 }
        function parenthesized() -> int { -(4611686018427387904) }
    ` })
}

test "integer literals outside the 64-bit range are rejected" {
    root.compiler.AssertHasCode(
        {
            "above_max.baml": `function main() -> int { 9223372036854775808 }`,
        },
        "E0152",
    );
    root.compiler.AssertHasCode(
        {
            "below_min.baml": `function main() -> int { -9223372036854775809 }`,
        },
        "E0152",
    );
    root.compiler.AssertHasCode(
        {
            "parenthesized.baml": `function main() -> int { -(9223372036854775808) }`,
        },
        "E0152",
    )
}

test "integer and hash-bounded generic map key annotations compile" {
    root.compiler.AssertCompiles({ "concrete.baml": `
        function main(nums: int[]) -> int {
            let counts: map<int, int> = {};
            for (let n in nums) {
                let _ = counts.set(n, (counts.get(n) ?? 0) + 1);
            }
            0
        }
    ` });
    root.compiler.AssertCompiles({ "generic.baml": `
        function passthrough<K, V>(items: map<K, V>) -> map<K, V> { items }
        function main() -> int { 0 }
    ` });
    root.compiler.AssertCompiles({ "alias.baml": `
        type IntKey = int
        function main() -> int {
            let counts: map<IntKey, int> = {};
            0
        }
    ` })
}

test "baml.Cleanup signature mismatch matrix reports E0120" {
    root.compiler.AssertHasCode(
        { "extra_param.baml": `
            class Bad {
                x: int,
                implements baml.Cleanup {
                    function cleanup(self, force: bool) -> void {}
                }
            }
            function main() -> int { 0 }
        ` },
        "E0120",
    );
    root.compiler.AssertHasCode(
        { "return_type.baml": `
            class Bad {
                x: int,
                implements baml.Cleanup {
                    function cleanup(self) -> string { "nope" }
                }
            }
            function main() -> int { 0 }
        ` },
        "E0120",
    );
    root.compiler.AssertHasCode(
        { "self_default.baml": `
            class Bad {
                x: int,
                implements baml.Cleanup {
                    function cleanup(self = null) -> void {}
                }
            }
            function main() -> int { 0 }
        ` },
        "E0120",
    );
    root.compiler.AssertHasCode(
        { "throws.baml": `
            class Bad {
                x: int,
                implements baml.Cleanup {
                    function cleanup(self) -> void throws baml.json.ParseError {
                        throw baml.json.ParseError { message: "boom" }
                    }
                }
            }
            function main() -> int { 0 }
        ` },
        "E0120",
    )
}

test "removed reflection reader spellings are unresolved once each" {
    root.compiler.AssertMultiRejected(
        { "main.baml": `
            function old_type_reader() -> reflect.Type {
                reflect.type_of<int>()
            }
            function old_value_reader(value: unknown) -> reflect.Type {
                reflect.type_of_value(value)
            }
        ` },
        [
            root.compiler.ExactDiagnostic {
                code: "E0003",
                message: "unresolved name: `reflect.type_of`",
            },
            root.compiler.ExactDiagnostic {
                code: "E0003",
                message: "unresolved name: `reflect.type_of_value`",
            },
        ],
    )
}

test "open TypeVar union without its TypeVar arm is non-exhaustive" {
    root.compiler.AssertHasCode(
        { "main.baml": `
            function tag_or_value<T>(x: T | string | null) -> T? {
                match (x) {
                    let s: string => null,
                    null => null,
                }
            }
            function main() -> int { 0 }
        ` },
        "E0062",
    )
}
