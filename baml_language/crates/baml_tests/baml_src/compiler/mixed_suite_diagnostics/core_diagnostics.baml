function assert_code_and_messages(
    files: map<string, string>,
    code: string,
    needles: string[],
) -> void throws never {
    for (borrow diagnostic in root.compiler.CompileDiagnostics(files)) {
        if (diagnostic.code != code) {
            continue;
        }
        own matches = true;
        for (borrow needle in needles) {
            if (!diagnostic.message.includes(needle)) {
                matches = false;
            }
        }
        if (matches) {
            return;
        }
    }
    baml.sys.panic(`expected ${code} diagnostic containing ${needles.join(", ")}`)
}

test "AnyClass requirement rejects a primitive implementor" {
    root.compiler.AssertHasCode(
        {
            "main.baml": `
                interface Tagged requires reflect.AnyClass {
                    function tag(self) -> string throws never
                }
                implements Tagged for int {
                    function tag(self) -> string { "primitive" }
                }
            `,
        },
        "E0125",
    )
}

test "AnyClass blanket bound does not expose members on nonclasses" {
    root.compiler.AssertHasCode(
        {
            "main.baml": `
                interface Wrapped {
                    function tag(self) -> string throws never
                }
                class Box<T> { value: T }
                implements<T extends reflect.AnyClass> Wrapped for Box<T> {
                    function tag(self) -> string { "wrapped:" + self.value.type().to_string() }
                }
                function bad(value: Box<int>) -> string { value.tag() }
            `,
        },
        "E0007",
    )
}

test "runtime names accept what a declaration may be called" {
    // Contextual keywords are names in source (`class C { prompt: string }`),
    // so a runtime-built class takes them too; a reserved keyword is not.
    own built = reflect.Class.new(
        "Probe",
        {
            "prompt": string.type(),
            "stream": int.type(),
            "type": int.type(),
            "_": int.type(),
        },
    );
    assert.equal(built.name(), "Probe");
    own rejected = reflect.Class.new("Nope", { "class": int.type() }) catch (error) {
        reflect.errors.CompilationError => error.diagnostics[0].code,
    };
    assert.equal(rejected, "E0010")
}

test "an in-body implements block belongs to its own class, not a namesake" {
    own diagnostics = root.compiler.CompileDiagnostics(
        {
            "main.baml": `
                interface Sized { function size(self) -> int }
                class A { n: int }
                class A {
                    size: int
                    implements Sized { function size(self) -> int { self.size } }
                }
            `,
        },
    );
    own codes = diagnostics.map((diagnostic) -> string { diagnostic.code });
    assert.is_true(codes.includes("E0011"));
    assert.is_true(!codes.includes("E0129"))
}

test "pending runtime type is not a static reflect Type" {
    root.compiler.AssertHasCode(
        {
            "main.baml": `
                function accepts_type(value: reflect.Type) -> bool { true }
                function main() -> bool {
                    let builder = reflect.Class.builder("StillPending")
                    accepts_type(builder.type())
                }
            `,
        },
        "E0001",
    )
}

test "let type operand must be a type value" {
    root.compiler.AssertHasCode(
        {
            "main.baml": `
                function generic<T>() -> bool { true }
                function main() -> bool {
                    let type Bad = 42;
                    generic<Bad>()
                }
            `,
        },
        "E0001",
    )
}

test "unknown values do not expose get_field" {
    assert_code_and_messages(
        {
            "main.baml": `
                function inspect(value: unknown) -> string {
                    value.get_field<string>("name")
                }
            `,
        },
        "E0007",
        ["get_field", "unknown"],
    )
}

test "computed generic argument diagnostic names let type" {
    assert_code_and_messages(
        {
            "main.baml": `
                function id<T>(value: T) -> T { value }
                function main() -> unknown {
                    let runtime_t = string.type()
                    id<runtime_t>("x")
                }
            `,
        },
        "E0002",
        ["let type T = runtime_t;"],
    )
}

test "top-level runtime type binding is rejected" {
    root.compiler.AssertHasMessage(
        {
            "main.baml": `
                let type T = string.type();
                function main() -> string { "unreachable" }
            `,
        },
        "`let type` binds a type for the rest of a block, so it is only allowed inside a body",
    )
}

test "block-scoped runtime type binding does not escape" {
    assert_code_and_messages(
        {
            "main.baml": `
                function invalid() -> unknown {
                    let t = string.type()
                    let escaped: unknown = {
                        let type T = t;
                        null
                    }
                    let invalid: T = escaped
                    invalid
                }
                function main() -> null { null }
            `,
        },
        "E0002",
        ["unresolved type", "T"],
    )
}
