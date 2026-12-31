function compile(source: string) -> reflect.Package {
    own package = reflect.Package.compile({ "main.baml": source });
    assert.equal(package.diagnostics().length(), 0);
    package
}

test "deferred writes do not change conditions at registration" {
    own package = compile(
        `
            function main(flag: bool) -> int {
                defer { flag = true; }
                if (flag) { 1 } else { 0 }
            }
        `,
    );
    own main = package.get_function<(bool) -> int>("root.main");
    assert.equal(main(false), 0);
    assert.equal(main(true), 1);
}

test "deferred conditions do not use registration time facts" {
    own package = compile(
        `
            class Observed { value: int }
            function main() -> int {
                own flag = true;
                flag = true;
                own observed = Observed { value: 0 };
                {
                    defer {
                        if (flag) { observed.value = 1; } else { observed.value = 2; }
                    }
                    flag = false;
                }
                observed.value
            }
        `,
    );
    own main = package.get_function<() -> int>("root.main");
    assert.equal(main(), 2);
}

test "nested scope deferred writes invalidate outer local facts" {
    own package = compile(
        `
            function main(flag: bool) -> int {
                flag = true;
                { defer { flag = false; } }
                if (flag) { 1 } else { 0 }
            }
        `,
    );
    own main = package.get_function<(bool) -> int>("root.main");
    assert.equal(main(true), 0);
}

test "diverging defer does not make subsequent statements unreachable" {
    compile(
        `
            function main() -> int {
                defer { baml.sys.panic("deferred panic"); }
                7
            }
        `,
    );
}

test "tail less block with diverging defer still has never type" {
    compile(
        `
            function main() -> int {
                defer { throw "deferred failure"; }
            }
        `,
    );
}

test "deferred writes in both branches stay invalidated after merging" {
    own package = compile(
        `
            function main(flag: bool, branch: bool) -> int {
                flag = true;
                if (branch) {
                    defer { flag = false; }
                } else {
                    defer { flag = false; }
                }
                if (flag) { 1 } else { 2 }
            }
        `,
    );
    own main = package.get_function<(bool, bool) -> int>("root.main");
    assert.equal(main(true, true), 2);
    assert.equal(main(true, false), 2);
}

test "defer registration preserves current facts until scope exit" {
    own package = reflect.Package.compile(
        {
            "main.baml": `
                function main(flag: bool) -> int {
                    flag = false;
                    defer { flag = true; }
                    if (flag) { 1 } else { 0 }
                }
            `,
        },
    );
    own diagnostics = package.diagnostics();
    assert.equal(diagnostics.length(), 1);
    assert.equal(diagnostics[0].code, "E0167");
    assert.is_true(diagnostics[0].headline.includes("always falsy"));
    own main = package.get_function<(bool) -> int>("root.main");
    assert.equal(main(true), 0);
}

test "catch arm deferred writes invalidate outer local facts" {
    own package = compile(
        `
            function main(flag: bool) -> int {
                flag = true;
                (throw "caught") catch (error) {
                    _ => { defer { flag = false; } },
                };
                if (flag) { 1 } else { 0 }
            }
        `,
    );
    own main = package.get_function<(bool) -> int>("root.main");
    assert.equal(main(true), 0);
}

test "match arm deferred writes invalidate outer local facts" {
    own package = compile(
        `
            function main(flag: bool, branch: bool) -> int {
                flag = true;
                match (branch) {
                    true => { defer { flag = false; } },
                    false => {},
                };
                if (flag) { 1 } else { 0 }
            }
        `,
    );
    own main = package.get_function<(bool, bool) -> int>("root.main");
    assert.equal(main(true, true), 0);
    assert.equal(main(true, false), 1);
}

test "break does not apply false loop facts after deferred writes" {
    own package = compile(
        `
            class Marker {}
            function main(value: Marker?) -> bool {
                while (value) {
                    defer { value = Marker {}; }
                    break;
                }
                if (value) { true } else { false }
            }
            function run() -> bool { main(Marker {}) }
        `,
    );
    own run = package.get_function<() -> bool>("root.run");
    assert.is_true(run());
}
