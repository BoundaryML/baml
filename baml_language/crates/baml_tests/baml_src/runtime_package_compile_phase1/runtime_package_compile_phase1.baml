// Native coverage for the language-observable parts of runtime package
// compilation. Host logger state and BexExternalValue layout remain Rust tests.

global RpcTestClient = openai.ResponsesClient.new(
    model = "unused-network-free",
    api_key = "unused",
)

function rpc_extract_spec<T>(document: string) -> ai.FunctionSpec<T> {
    ai.FunctionSpec<T> {
        spec_name: "rpc_extract",
        target_function: rpc_extract<T>,
        args: { "document": document },
        default_client: openai.ResponsesClient.new(
            model = "unused-network-free",
            api_key = "unused",
        ),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`Extract the document using this schema:\n${ctx.output_format()}`,
    }
}

function rpc_extract<T>(document: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> T {
    rpc_extract_spec<T>(document = document).call(client = own client, on_event = own on_event)
}

function rpc_extract_parse<T>(json: string) -> T {
    sap.parse<T>(json)
}

function rpc_extract_render_prompt<T>(document: string) -> ai.Prompt {
    rpc_extract_spec<T>(document = document).prompt()
}

function rpc_compile_method_plugin() -> reflect.Package {
    // Mount a deliberately small package. `Package.current()` is the entire
    // native corpus here, unlike the standalone source used by the old Rust
    // wrapper, and exporting that whole corpus would obscure this contract.
    own app = reflect.Package.compile(
        {
            "app.baml": `
                interface Describable {
                    function describe(self) -> string throws never
                    function shout(self) -> string throws never {
                        self.describe().to_upper_case()
                    }
                }

                class Host {
                    name: string
                    implements baml.Clone {}
                    function greet(self, punct: string) -> string throws never {
                        "hi " + self.name + punct
                    }
                    function make(name: string) -> Host throws never {
                        Host { name: name }
                    }
                    implements Describable {
                        function describe(self) -> string throws never {
                            "host<" + self.name + ">"
                        }
                    }
                }

                class Other { id: int }
                implement Describable for Other {
                    function describe(self) -> string throws never {
                        "other#" + self.id.to_string()
                    }
                }

                function describe_all(items: Describable[]) -> string throws never {
                    own out = ""
                    for (borrow item in items) { out = out + item.describe() + ";" }
                    out
                }
            `,
        },
    );
    reflect.Package.compile(
        {
            "plugin.baml": `
                class Widget { name: string implements baml.Clone {} }

                implement app.Describable for Widget {
                    function describe(self) -> string throws never {
                        "widget<" + self.name + ">"
                    }
                }

                function make_widget(name: string) -> Widget throws never {
                    Widget { name: name }
                }
                function call_host_inherent(
                    h: app.Host,
                ) -> string throws never {
                    h.greet("!")
                }
                function call_host_static(name: string) -> string throws never {
                    app.Host.make(name).greet("?")
                }
                function call_host_impl_block(
                    h: app.Host,
                ) -> string throws never {
                    h.describe()
                }
                function call_host_default(
                    h: app.Host,
                ) -> string throws never {
                    h.shout()
                }
                function call_other_out_of_body(
                    o: app.Other,
                ) -> string throws never {
                    o.describe()
                }
                function existential(
                    d: app.Describable,
                ) -> string throws never {
                    d.describe()
                }
                function pass_through(
                    items: app.Describable[],
                ) -> string throws never {
                    app.describe_all(items)
                }

                function exercise() -> string throws never {
                    own widget = make_widget("w1")
                    own host = app.Host { name: "h" }
                    own parts = [
                        widget.describe(),
                        widget.shout(),
                        app.describe_all([widget.clone(), host.clone(), app.Other { id: 7 }]),
                        call_host_inherent(host),
                        call_host_static("s"),
                        call_host_impl_block(host),
                        call_host_default(host),
                        call_other_out_of_body(app.Other { id: 3 }),
                        existential(widget),
                        pass_through([widget, host]),
                    ]
                    parts.join("|")
                }
            `,
        },
        packages = { "app": app },
    )
}

test "method-bearing interface crosses a runtime package mount" {
    own pkg = rpc_compile_method_plugin();
    own exercise = pkg.get_function<() -> string>("root.exercise");
    assert.equal(
        exercise(),
        "widget<w1>|WIDGET<W1>|widget<w1>;host<h>;other#7;|hi h!|hi s?|host<h>|HOST<H>|other#3|widget<w1>|widget<w1>;host<h>;",
    )
}

test "mounted method stubs do not shadow their owner" {
    assert.equal(rpc_compile_method_plugin().diagnostics().length(), 0)
}

test "mounted associated bindings resolve earlier Self witnesses before emit" {
    own app = reflect.Package.compile(
        {
            "app.baml": `
                interface Batch {
                    type Item
                    type Items

                    function all(self) -> Self.Items throws never
                }
            `,
        },
    );
    own consumer = reflect.Package.compile(
        {
            "consumer.baml": `
                class IntBatch {
                    values: int[]

                    implements app.Batch {
                        type Item = int
                        type Items = Self.Item[]

                        function all(self) -> Self.Items throws never {
                            self.values.clone()
                        }
                    }
                }

                class QualifiedIntBatch {
                    values: int[]

                    implements app.Batch {
                        type Item = int
                        type Items = (Self as app.Batch).Item[]

                        function all(self) -> Self.Items throws never {
                            self.values.clone()
                        }
                    }
                }

                function total(batch: app.Batch<Item = int, Items = int[]>) -> int throws never {
                    own result = 0
                    for (borrow value in batch.all()) {
                        result += value
                    }
                    result
                }

                function exercise() -> int throws never {
                    total(IntBatch { values: [2, 3, 5] })
                }

                function exercise_qualified() -> int throws never {
                    total(QualifiedIntBatch { values: [7, 11] })
                }
            `,
        },
        packages = { "app": app },
    );
    if (consumer.diagnostics().length() != 0) {
        throw consumer.diagnostics()[0].message
    }
    own exercise = consumer.get_function<() -> int>("root.exercise");
    own exercise_qualified = consumer.get_function<() -> int>("root.exercise_qualified");
    assert.equal(exercise(), 10);
    assert.equal(exercise_qualified(), 18)
}

test "mounted interface impl missing a required method reports E0113" {
    own app = reflect.Package.compile(
        {
            "app.baml": `
                interface Required {
                    function required(self) -> string throws never
                }
            `,
        },
    );
    own result = reflect.Package.compile(
        {
            "consumer.baml": `
                class Incomplete {
                    implements app.Required {}
                }
            `,
        },
        packages = { "app": app },
    ) catch (e) {
        reflect.errors.CompilationError => e.diagnostics.clone(),
    };
    if (result is reflect.Diagnostic[]) {
        assert.equal(
            result
                .filter((diagnostic) -> bool {
                    diagnostic.code == "E0113" && diagnostic.message.includes("required")
                })
                .length(),
            1,
        )
    } else {
        throw "incomplete mounted impl compiled without E0113"
    }
}

test "runtime-compiled ToString on a reflected type dispatches" {
    own pkg = reflect.Package.compile(
        {
            "main.baml": `
                class C {}
                function render() -> string {
                    reflect.Type.of_value(C {}).to_string()
                }
            `,
        },
    );
    own render = pkg.get_function<() -> string>("root.render");
    assert.equal(render(), "C")
}

function rpc_schema_package() -> reflect.Package {
    reflect.Package.compile(
        {
            "schema.baml": `
                class ExtractedRecord {
                    account: string
                    amount: int
                }
            `,
        },
    )
}

test "runtime schema compiles parses and encodes" {
    own pkg = rpc_schema_package();
    own record_t = pkg.get_class("root.ExtractedRecord");
    let type Record = record_t;
    own record = rpc_extract_parse<Record>(`{"account":"AC-1","amount":42}`);
    assert.equal(baml.json.from(record), { "account": "AC-1", "amount": 42 })
}

function rpc_compare_hot<T extends baml.ops.Compare>(value: T, n: int) -> int throws never {
    own count = 0;
    for (own i = 0; i < n; i += 1) {
        if (value <= value) {
            count += 1
        } else {
            count -= 1
        }
    }
    count
}

test "runtime-compiled code dispatches through static stdlib impls" {
    own package = reflect.Package.compile(
        {
            "dispatch.baml": `
                function compare_hot<T extends baml.ops.Compare>(
                    value: T,
                    n: int,
                ) -> int throws never {
                    own count = 0
                    for (own i = 0; i < n; i += 1) {
                        if (value <= value) { count += 1 } else { count -= 1 }
                    }
                    count
                }
                function run(n: int) -> int throws never {
                    compare_hot<int>(7, n)
                }
            `,
        },
    );
    own run = package.get_function<(int) -> int>("root.run");
    own before_gc = run(100);
    baml.sys.collect_garbage();
    assert.equal(before_gc, 100);
    assert.equal(run(100), rpc_compare_hot<int>(7, 100))
}

class RpcUser {
    name: string,
    age: int,
}

test "exact runtime types preserve static generic JSON calls" {
    own original = RpcUser { name: "Ada", age: 30 };
    own decoded = RpcUser.from_json(original.to_json());
    assert.equal(decoded.name, "Ada")
}

test "render prompt uses the runtime package schema" {
    own record_t = rpc_schema_package().get_class("root.ExtractedRecord");
    let type Record = record_t;
    own prompt = rpc_extract_render_prompt<Record>("sample document").text();
    assert.contains(prompt, "account");
    assert.contains(prompt, "amount")
}

test "runtime package declarations are stable per package and generative per compile" {
    own files = { "schema.baml": `class ExtractedRecord { account: string amount: int }` };
    own first = reflect.Package.compile(files);
    own second = reflect.Package.compile(files);
    own a = first.get_class("root.ExtractedRecord");
    own a_again = first.get_class("root.ExtractedRecord");
    own b = second.get_class("root.ExtractedRecord");
    assert.equal(a.as_type(), a_again.as_type());
    assert.is_true(a.as_type() != b.as_type())
}

test "runtime package and declarations survive major collection" {
    own pkg = rpc_schema_package();
    own before = pkg.get_class("root.ExtractedRecord");
    baml.sys.collect_garbage();
    own after = pkg.get_class("root.ExtractedRecord");
    assert.equal(before.as_type(), after.as_type())
}

test "runtime compile honors namespaces and mounted dependencies" {
    own base = reflect.Package.compile({ "models/base.baml": `class Base { id: string }` });
    own child = reflect.Package.compile(
        { "child.baml": `class Child { base: dep.models.Base }` },
        packages = { "dep": base },
    );
    assert.is_true(base.find_class("root.models.Base") != null);
    assert.is_true(child.find_class("root.Child") != null);
    assert.equal(child.diagnostics().length(), 0)
}

test "mounted runtime types do not leak into phantom stub diagnostics" {
    own runtime_minted = reflect.Class.new("RpcRuntimeMinted", { "value": string.type() });
    own app = reflect.Package.compile({ "app.baml": `function ready() -> bool { true }` }).with_types(
        { "RpcRuntimeMinted": runtime_minted },
    );
    own dependency = reflect.Package.compile(
        {
            "dependency.baml": `
                interface CarriesRuntimeMint {
                    item: app.RpcRuntimeMinted
                }
                function make_runtime_minted() -> app.RpcRuntimeMinted {
                    app.RpcRuntimeMinted { value: "ok" }
                }
            `,
        },
        packages = { "app": app },
    );
    own consumer = reflect.Package.compile(
        { "consumer.baml": `function ready() -> bool { true }` },
        packages = { "dependency": dependency },
    );
    assert.equal(consumer.diagnostics().length(), 0)
}

function rpc_simple_function_package() -> reflect.Package {
    reflect.Package.compile({ "main.baml": `function Present(value: string) -> string { value }` })
}

test "find_function absence is null" {
    assert.is_true(
        rpc_simple_function_package().find_function<(string) -> string>("root.Missing") == null,
    )
}

test "get_function mismatch throws compiler subtyping diagnostic" {
    own result = rpc_simple_function_package().find_function<(int) -> string>("root.Present") catch (e) {
        reflect.errors.CompilationError => e.diagnostics.clone(),
    };
    if (result is reflect.Diagnostic[]) {
        assert.is_true(
            result
                .filter((diagnostic) -> bool {
                    diagnostic.code == "E0001" && diagnostic.message.includes("not a subtype")
                })
                .length()
                > 0,
        )
    } else {
        throw "mismatched function contract did not throw"
    }
}

function rpc_generic_package() -> reflect.Package {
    reflect.Package.compile(
        {
            "main.baml": `
                function Extract<T>(document: string) -> T {
                    sap.parse<T>(document)
                }
                function Describe<T>(document: string) -> ai.Prompt {
                    // Only the body needs T; the signature does not mention it.
                    own _ = sap.parse<T>(document);
                    ai.Prompt { _messages: [] }
                }
            `,
        },
    )
}

test "unspecialized generic get_function reports the reflection limit" {
    own result = rpc_generic_package().find_function<(string) -> string>("root.Extract") catch (e) {
        reflect.errors.CompilationError => e.diagnostics.clone(),
    };
    if (result is reflect.Diagnostic[]) {
        assert.is_true(
            result
                .filter((diagnostic) -> bool {
                    diagnostic.code == "E0165"
                        && diagnostic.message.includes(
                            "signature still mentions its own type parameters",
                        )
                })
                .length()
                > 0,
        )
    } else {
        throw "unspecialized generic extraction did not throw"
    }
}

test "function listing omits unspecialized generics" {
    own pkg = reflect.Package.compile(
        {
            "main.baml": `
                function identity<T>(own value: T) -> T { value }
                function Present(value: string) -> string { value }
            `,
        },
    );
    own functions = pkg.functions();
    assert.is_true(functions.get("root.identity") == null);
    assert.is_true(functions.get("root.Present") != null)
}

test "a second generic function's extraction reports the reflection limit" {
    own result = rpc_generic_package().find_function<(string) -> ai.Prompt>("root.Describe") catch (e) {
        reflect.errors.CompilationError => e.diagnostics.clone(),
    };
    if (result is reflect.Diagnostic[]) {
        assert.is_true(
            result
                .filter((diagnostic) -> bool {
                    diagnostic.code == "E0165"
                })
                .length()
                > 0,
        )
    } else {
        throw "generic function extraction did not throw"
    }
}

test "generic function remains in function listing" {
    assert.is_true(rpc_generic_package().functions().get("root.Describe") != null)
}

test "alias maps are order-independent and cannot shadow stdlib" {
    own root_package = reflect.Package.compile(
        {
            "app.baml": `
                class AgentState { goal: string history: string[] }
                function Plan(state: AgentState) -> string {
                    "planned " + state.goal
                }
            `,
        },
    );
    own generated = reflect.Package.compile(
        {
            "main.baml": `
                function Read(state: app.AgentState) -> string {
                    app.Plan(state)
                        + ":"
                        + baml.Array.length(["o", "k"]).to_string()
                }
                function main() -> string {
                    Read(app.AgentState { goal: "ordered", history: [] })
                }
            `,
        },
        packages = { "z_last": root_package, "app": root_package },
    );
    own main = generated.get_function<() -> string>("root.main");
    assert.equal(main(), "planned ordered:2");

    own rejected = false;
    own _ = reflect.Package.compile(
        { "main.baml": `function main() -> int { 1 }` },
        packages = { "baml": root_package },
    ) catch (e) {
        reflect.errors.CompilationError => {
            rejected = true
        },
    };
    assert.is_true(rejected)
}

test "package tests enumerate invocable zero-argument functions" {
    own pkg = reflect.Package.compile(
        {
            "main.baml": `
                test "enumerated package test" {
                    assert.equal(1, 1)
                }
            `,
        },
    );
    own tests = pkg.tests();
    borrow run = tests.get("root::enumerated package test") ?? throw "test not enumerated";
    run();
    assert.equal(tests.length(), 1)
}

test "one package under two aliases is one package" {
    own root_package = reflect.Package.compile({ "twin.baml": `class Twin { x: int }` });
    own generated = reflect.Package.compile(
        {
            "main.baml": `
                function cross(
                    own value: app.Twin,
                ) -> z_last.Twin {
                    own same: z_last.Twin = value
                    same
                }
                function main() -> int {
                    cross(app.Twin { x: 7 }).x
                }
            `,
        },
        packages = { "app": root_package, "z_last": root_package },
    );
    if (generated.diagnostics().length() != 0) {
        throw generated.diagnostics()[0].message
    }
    own main = generated.get_function<() -> int>("root.main");
    assert.equal(main(), 7)
}

test "an implementation overlapping a standard library blanket is rejected" {
    own codes = {
        reflect.Package.compile({ "main.baml": `
            class Point { x: int }
            implement baml.Concrete for Point {}
        ` });
        []
    } catch (e) {
        reflect.errors.CompilationError =>
            e.diagnostics.map((diagnostic) -> string { diagnostic.code }),
    };
    assert.equal(codes, ["E0132"])
}

test "a mounted alias fills a default from an associated type declared after it" {
    own lib = reflect.Package.compile({ "lib.baml": `
        interface Source {
            type List = Self.Item[]
            type Item = string
            function all(self) -> Self.List throws never
        }
        type IntSource = Source<Item = int>
    ` });
    own app = reflect.Package.compile(
        { "main.baml": `
            function all(source: lib.IntSource) -> int[] throws never { source.all() }
        ` },
        packages = { "lib": lib },
    );
    assert.equal(app.diagnostics().length(), 0)
}
