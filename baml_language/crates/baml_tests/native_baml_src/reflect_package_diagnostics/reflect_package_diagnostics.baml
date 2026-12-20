// Tests for `reflect.Package.diagnostics()` on dynamic and static packages
// across Native (Cranelift) and WebAssembly AOT backends.

test "dynamic package surfaces always-truthy condition warning with structured fields" {
    let source = `function main() -> string { if (true) { "taken" } else { "unreachable" } }`;
    let pkg = reflect.Package.compile({ "main.baml": source });
    let diags = pkg.diagnostics();
    assert.equal(diags.length(), 1);
    let d = diags[0];
    assert.equal(d.code, "E0167");
    assert.equal(d.severity, "warning");
    assert.equal(d.phase, "type");
    assert.is_true(d.message.includes("always truthy"));
    assert.is_true(d.headline.includes("always truthy"));
    let sp = d.span ?? baml.sys.panic("expected primary span on diagnostic");
    assert.equal(sp.file, "main.baml");
    assert.equal(source.slice(sp.start, sp.end), "true");
    let primary = d.annotations.find((annotation) -> {
        annotation.is_primary
    })
        ?? baml.sys.panic("expected primary annotation");
    assert.equal(primary.span.file, "main.baml");
    assert.equal(source.slice(primary.span.start, primary.span.end), "true");
    let secondary = d.annotations.find((annotation) -> {
        !annotation.is_primary
    })
        ?? baml.sys.panic("expected secondary annotation");
    assert.equal(secondary.message, "this branch is unreachable");
    assert.is_true(source.slice(secondary.span.start, secondary.span.end).includes("unreachable"));
    let main = pkg.get_function<() -> string>("root.main");
    assert.equal(main(), "taken");
}

test "dynamic package surfaces uncalled function warning with headline and label" {
    let source = `
        function condition() -> bool { false }
        function main() -> string {
            if (condition) { "taken" } else { "unreachable" }
        }
    `;
    let pkg = reflect.Package.compile({ "main.baml": source });
    let diags = pkg.diagnostics();
    assert.equal(diags.length(), 1);
    let d = diags[0];
    assert.equal(d.code, "E0167");
    assert.equal(d.severity, "warning");
    assert.equal(d.phase, "type");
    assert.equal(d.headline, "function `condition` is always truthy");
    let label = d.primary_label ?? baml.sys.panic("expected primary label");
    assert.is_true(label.includes("did you mean to call this function?"));
    assert.equal(d.annotations.length(), 2);
    assert.equal(d.related_info.length(), 0);
}

test "dynamic package surfaces unreachable code warning" {
    let source = `function main(flag: bool) -> int { while (flag || true) {} 0 }`;
    let pkg = reflect.Package.compile({ "main.baml": source });
    let diags = pkg.diagnostics();
    assert.equal(diags.length(), 1);
    let d = diags[0];
    assert.equal(d.code, "E0146");
    assert.equal(d.severity, "warning");
    let reason = d.annotations.find((annotation) -> {
        !annotation.is_primary
    })
        ?? baml.sys.panic("expected secondary annotation for never-ending loop");
    assert.equal(
        reason.message,
        "this loop never ends: its condition is always truthy and its body never breaks",
    );
    assert.equal(source.slice(reason.span.start, reason.span.end), "flag || true");
}

test "dynamic package current() reports its own diagnostics" {
    let source = `
        function own_warning_count() -> int throws never {
            reflect.Package.current().diagnostics().length()
        }
        function main() -> string {
            if (true) { "taken" } else { "unreachable" }
        }
    `;
    let pkg = reflect.Package.compile({ "main.baml": source });
    assert.equal(pkg.diagnostics().length(), 1);
    let own_count = pkg.get_function<() -> int>("root.own_warning_count");
    assert.equal(own_count(), 1);
}

test "clean dynamic package returns empty diagnostics" {
    let pkg = reflect.Package.compile({
        "main.baml": `function add(a: int, b: int) -> int throws never { a + b }`,
    });
    assert.equal(pkg.diagnostics().length(), 0);
    let add = pkg.get_function<(int, int) -> int>("root.add");
    assert.equal(add(20, 22), 42);
}

test "static current and root packages return empty diagnostics" {
    assert.equal(reflect.Package.current().diagnostics().length(), 0);
    assert.equal(reflect.Package.root().diagnostics().length(), 0);
}
