// What the compiler accepts and refuses around `baml.Clone`. Its own file, so
// that a suite can run `clone.baml` without the compiler helpers.

// ─── names a program already uses ─────────────────────────────────────────────

test "a program's own Clone and clone keep their meaning" {
    root.compiler.AssertCompiles({ "main.baml": `
        class Clone { n: int }

        class Doc {
            text: string

            function clone(self, suffix: string) -> string throws never {
                self.text + suffix
            }
        }

        interface Copier {
            function clone(self) -> int throws never
        }

        class Page {
            implements Copier {
                function clone(self) -> int throws never { 1 }
            }
        }

        function copy<T extends Copier>(value: T) -> int throws never {
            value.clone()
        }

        function main() -> string throws never {
            own both = Clone { n: Page {}.clone() + copy(Page {}) };
            Doc { text: "a" }.clone("b")
        }
    ` })
}

/// A program whose own interface gives `int` a `clone` too.
function two_clones(call: string) -> string throws never {
    `
        interface Copier {
            function clone(self) -> string throws never
        }
        implement Copier for int {
            function clone(self) -> string throws never { "copied" }
        }
        function main(value: int) -> string throws never {
            ${call}
        }
    `
}

test "a second clone on a built-in type is called through its interface" {
    root.compiler.AssertCompiles({ "main.baml": two_clones("value.upcast<Copier>().clone()") });
    root.compiler.AssertHasMessage(
        { "main.baml": two_clones("value.clone()") },
        "method `clone` on class `int` is declared by multiple interfaces: `Copier`, `baml.Clone`",
    )
}

// ─── what is refused ──────────────────────────────────────────────────────────

function twice_of(argument: string) -> string throws never {
    `
        class Plain { n: int }
        function twice<T extends baml.Clone>(value: T) -> T[] throws never {
            [value.clone(), value.clone()]
        }
        function main(plain: Plain, plains: Plain[]) -> void throws never {
            twice(${argument});
        }
    `
}

test "a class without Clone is refused where the bound asks for it" {
    root.compiler.AssertHasMessage(
        { "main.baml": twice_of("plain") },
        "type `Plain` does not implement interface `baml.Clone`",
    )
}

test "a list of a class without Clone is refused where the bound asks for it" {
    root.compiler.AssertHasMessage({ "main.baml": twice_of("plains") }, "`baml.Clone`")
}

test "a list of a class without Clone has no clone" {
    root.compiler.AssertHasMessage(
        { "main.baml": `
            class Plain { n: int }
            function main(plains: Plain[]) -> Plain[] throws never {
                plains.clone()
            }
        ` },
        "no member `clone`",
    )
}
