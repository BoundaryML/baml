// Under ownership, safe BAML forbids constructing cyclic owned graphs
// (`cyc.next = own cyc`) at compile time. (The runtime `<...>` cycle-formatting
// guard is tested separately via an unsafe MIR helper in `cranelift_e2e.rs`.)

test "a self-referencing object renders with a cycle marker" {
    own rejected = {
        own _ = reflect.Package.compile({ "main.baml": `
            class CycNode {
                label: string,
                mut next: CycNode?,
            }
            function f() -> string throws never {
                own cyc = CycNode { label: "loop", next: null };
                cyc.next = cyc;
                \`\${cyc}\`
            }
        ` });
        false
    } catch (e) {
        reflect.errors.CompilationError => e.diagnostics.some((d) -> bool {
            d.message.includes("was given")
        }),
        _ => false,
    };
    assert.is_true(rejected)
}
