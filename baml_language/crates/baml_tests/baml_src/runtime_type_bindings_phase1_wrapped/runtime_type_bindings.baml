// Native ports of Phase-1 Rust integration tests.

function source_1() -> string {
    `
        function main() -> bool {
            own pkg = reflect.Package.compile({ "items.baml": \`
                class Item { value: string }
                function Items() -> Item[] { [Item { value: "bound" }] }
            \` })
            own item_ct = pkg.get_class("root.Item")
            own binding_evaluations: int = 0
            own operand = () -> {
                binding_evaluations += 1
                item_ct.as_type()
            }

            own escaped: unknown = {
                type T = operand();
                if (reflect.Type.of<T>() != item_ct.as_type()) {
                    throw "reflect.Type.of<T>() did not preserve the bound value"
                }
                own get_items = pkg.get_function<() -> T[]>("root.Items")
                own items: T[] = get_items()
                own item: T = items[0]
                if (reflect.Type.of_value(item) != reflect.Type.of<T>()) {
                    throw "typed result did not retain T"
                }
                item
            }

            binding_evaluations == 1
                && reflect.Type.of_value(escaped) == item_ct.as_type()
        }
    `
}

function source_2() -> string {
    `
        function main() -> bool {
            own string_t = string.type()
            own int_t = int.type()
            own check = (bound: reflect.Type) -> {
                type T = bound;
                reflect.Type.of<T>() == bound
            }

            type T = string_t;
            own inner = {
                type T = int_t;
                reflect.Type.of<T>() == int_t
            }
            reflect.Type.of<T>() == string_t && inner && check(int_t)
        }
    `
}

function source_3() -> string {
    `
        interface Parser<Out> {
            function parse_it(self, text: string) -> Out throws unknown
            function describe(self) -> string throws never
        }

        class Holder<T> {
            function new() -> Holder<T> throws never {
                Holder {}
            }

            implements Parser<T> {
                function parse_it(self, text: string) -> T {
                    sap.parse<T>(text)
                }

                function describe(self) -> string throws never {
                    reflect.Type.of<T>().to_string()
                }
            }
        }

        function main() -> string {
            own output_type = reflect.Class.new("RuntimeOutput", {
                "name": string.type(),
            }).as_type()
            type Out = output_type;

            own holder = Holder<Out>.new()
            own parsed = holder.parse_it(\`{"name":"Pixel"}\`)
            \`\${holder.describe()}|\${reflect.Class.get_field<string>(parsed, "name")}\`
        }
    `
}

function source_4() -> string {
    `
        global DefaultClient = openai.ResponsesClient.new(
            model = "gpt-4o-mini",
            api_key = "test-key",
            base_url = "http://localhost:1234",
        );

        class ProbeClient {
            reply: string,
            requests: string[],

            implements ai.Client {
                function requested_model(self) -> string {
                    "probe"
                }
                function provider(self) -> string {
                    "test"
                }

                function render(self, input: ai.ModelTurnInput) -> baml.http.Request {
                    own prompt = (input.prompt)(ai.internal.build_output_format(input.output_type)).text();
                    own _ = self.requests.push(prompt);
                    baml.http.Request { method: "POST", url: "https://probe.invalid", headers: {}, body: prompt }
                }

                function invoke(self, input: ai.ModelTurnInput) -> ai.ModelTurn {
                    own _ = self.render(input);
                    ai.ModelTurn {
                        child_turns: [],
                        calls: [],
                        content: [ai.content.Text { text: self.reply }],
                        stop_reason: ai.content.StopReason.Complete,
                    }
                }
            }
        }

        function DynamicOutput_spec<T>() -> ai.FunctionSpec<T> {
            ai.FunctionSpec<T> {
                spec_name: "DynamicOutput",
                target_function: DynamicOutput<T>,
                args: {},
                default_client: DefaultClient,
                toolbox: ai.tools.Toolbox.new([]),
                prompt_template: (output_format: ai.OutputFormat) -> {
                    own ctx = ai.internal.SpecCtx { _output_format: output_format };
                    ai.internal.assemble_llm_prompt([ctx.output_format()], [])
                },
            }
        }

        function DynamicOutput<T>() -> T {
            DynamicOutput_spec<T>().call()
        }

        function main() -> string {
            own output_type = reflect.Class.new("RuntimeOutput", {
                "name": string.type(),
            }).as_type()
            type Out = output_type;

            // Control: the direct SAP call has always worked.
            own direct = sap.parse<Out>(\`{"name":"Pixel"}\`)

            own run = ai.Agent.new(
                client = ProbeClient { reply: \`{"name":"Pixel"}\`, requests: [] },
            ).run(DynamicOutput_spec<Out>())

            own direct_name = reflect.Class.get_field<string>(direct, "name")
            own agent_name = reflect.Class.get_field<string>(run.value, "name")
            \`\${direct_name}|\${agent_name}\`
        }
    `
}

function source_5() -> string {
    `
        global DefaultClient = openai.ResponsesClient.new(
            model = "gpt-4o-mini",
            api_key = "test-key",
            base_url = "http://localhost:1234",
        );

        class ProbeClient {
            reply: string,
            requests: string[],

            implements ai.Client {
                function requested_model(self) -> string {
                    "probe"
                }
                function provider(self) -> string {
                    "test"
                }

                function render(self, input: ai.ModelTurnInput) -> baml.http.Request {
                    own prompt = (input.prompt)(ai.internal.build_output_format(input.output_type)).text();
                    own _ = self.requests.push(prompt);
                    baml.http.Request { method: "POST", url: "https://probe.invalid", headers: {}, body: prompt }
                }

                function invoke(self, input: ai.ModelTurnInput) -> ai.ModelTurn {
                    own _ = self.render(input);
                    ai.ModelTurn {
                        child_turns: [],
                        calls: [],
                        content: [ai.content.Text { text: self.reply }],
                        stop_reason: ai.content.StopReason.Complete,
                    }
                }
            }
        }

        function DynamicOutput_spec<T>() -> ai.FunctionSpec<T> {
            ai.FunctionSpec<T> {
                spec_name: "DynamicOutput",
                target_function: DynamicOutput<T>,
                args: {},
                default_client: DefaultClient,
                toolbox: ai.tools.Toolbox.new([]),
                prompt_template: (output_format: ai.OutputFormat) -> {
                    own ctx = ai.internal.SpecCtx { _output_format: output_format };
                    ai.internal.assemble_llm_prompt([ctx.output_format()], [])
                },
            }
        }

        function DynamicOutput<T>() -> T {
            DynamicOutput_spec<T>().call()
        }

        function main() -> string {
            own minted_class = reflect.Class.new("MintedRecord", {
                "minted_field": string.type(),
            }).as_type()
            type MintedRecord = minted_class;
            own class_client = ProbeClient { reply: \`{"minted_field":"ok"}\`, requests: [] }
            own _ = ai.Agent.new(
                client = class_client,
            ).run(DynamicOutput_spec<MintedRecord>())

            own minted_enum = reflect.Enum.new(
                "MintedChoice",
                ["PENDING", "RUNNING"],
            ).as_type()
            type MintedChoice = minted_enum;
            own enum_client = ProbeClient { reply: \`"RUNNING"\`, requests: [] }
            own _ = ai.Agent.new(
                client = enum_client,
            ).run(DynamicOutput_spec<MintedChoice>())

            own alpha = reflect.Class.new("AlphaShape", {
                "alpha_only": string.type(),
            }).as_type()
            own beta = reflect.Class.new("BetaShape", {
                "beta_only": int.type(),
            }).as_type()
            own union = reflect.Union.new([alpha, beta]).as_type()
            type MintedUnion = union;
            own union_client = ProbeClient { reply: \`{"alpha_only":"ok"}\`, requests: [] }
            own _ = ai.Agent.new(
                client = union_client,
            ).run(DynamicOutput_spec<MintedUnion>())

            own package = reflect.Package.compile({ "compiled.baml": \`
                class CompiledRecord { compiled_field: string }
            \` })
            own compiled = package.get_class("root.CompiledRecord").as_type()
            type CompiledRecord = compiled;
            own compiled_client = ProbeClient { reply: \`{"compiled_field":"ok"}\`, requests: [] }
            own _ = ai.Agent.new(
                client = compiled_client,
            ).run(DynamicOutput_spec<CompiledRecord>())

            own class_prompt = class_client.requests.at(0) ?? throw "missing class request"
            own enum_prompt = enum_client.requests.at(0) ?? throw "missing enum request"
            own union_prompt = union_client.requests.at(0) ?? throw "missing union request"
            own compiled_prompt = compiled_client.requests.at(0) ?? throw "missing compiled request"
            \`\${class_prompt}~~\${enum_prompt}~~\${union_prompt}~~\${compiled_prompt}\`
        }
    `
}

function source_6() -> string {
    `
        interface Probe<Out> {
            function same(self, t: reflect.Type) -> bool throws never
            function same_from_default(self, t: reflect.Type) -> bool throws never {
                reflect.Type.of<Out>() == t
            }
        }

        interface Relay<Out> {
            function relay(self, t: reflect.Type) -> bool throws unknown
        }

        class Holder<T> {
            function new() -> Holder<T> throws never {
                Holder {}
            }

            implements Probe<T> {
                function same(self, t: reflect.Type) -> bool throws never {
                    reflect.Type.of<T>() == t
                }
            }

            implements Relay<T> {
                function relay(self, t: reflect.Type) -> bool {
                    // Two-hop: the second interface operand is materialized
                    // inside this frame, so it has to carry the identity on.
                    Holder<T>.new().same(t)
                }
            }
        }

        function main() -> string {
            own output_type = reflect.Class.new("RuntimeOutput", {
                "name": string.type(),
            }).as_type()
            type Out = output_type;

            own holder = Holder<Out>.new()
            own impl_method = holder.same(output_type)
            own default_method = holder.same_from_default(output_type)
            own two_hop = holder.relay(output_type)
            \`\${impl_method}|\${default_method}|\${two_hop}\`
        }
    `
}

function source_7() -> string {
    `
        class Entry {
            key: reflect.Type,
            label: string,
        }

        interface Named<Out> {
            function label(self, first: Entry, second: Entry) -> string throws never
        }

        class Holder<T> {
            function new() -> Holder<T> throws never {
                Holder {}
            }

            implements Named<T> {
                function label(self, first: Entry, second: Entry) -> string throws never {
                    own wanted = reflect.Type.of<T>()
                    if (first.key == wanted) {
                        first.label
                    } else if (second.key == wanted) {
                        second.label
                    } else {
                        "missing"
                    }
                }
            }
        }

        function main() -> string {
            own first_type = reflect.Class.new("Shape", {
                "name": string.type(),
            }).as_type()
            own second_type = reflect.Class.new("Shape", {
                "name": string.type(),
            }).as_type()
            type First = first_type;
            type Second = second_type;

            own first_entry = Entry { key: first_type, label: "first" }
            own second_entry = Entry { key: second_type, label: "second" }

            own first_hit = Holder<First>.new().label(first_entry, second_entry)
            own second_hit = Holder<Second>.new().label(first_entry, second_entry)
            \`\${first_hit}|\${second_hit}\`
        }
    `
}

function source_8() -> string {
    `
        interface Probe<Out> {
            function same(self, t: reflect.Type) -> bool throws never
        }

        class Holder<T> {
            function new() -> Holder<T> throws never {
                Holder {}
            }

            implements Probe<T> {
                function same(self, t: reflect.Type) -> bool throws never {
                    reflect.Type.of<T>() == t
                }
            }
        }

        function main() -> string {
            own mine = reflect.Class.new("Shape", {
                "name": string.type(),
            }).as_type()
            own other = reflect.Class.new("Shape", {
                "name": string.type(),
            }).as_type()
            type Mine = mine;

            own holder = Holder<Mine>.new()
            own own_mint = holder.same(mine)
            own foreign_mint = holder.same(other)

            own static_holder = Holder<string>.new()
            own static_match = static_holder.same(string.type())
            own static_miss = static_holder.same(int.type())
            \`\${own_mint}|\${foreign_mint}|\${static_match}|\${static_miss}\`
        }
    `
}

function source_9() -> string {
    `
        interface Probe<Out> {
            function same(self, t: reflect.Type) -> bool throws never
            function name(self) -> string throws never {
                reflect.Type.of<Out>().to_string()
            }
        }

        class Holder<T> {
            function new() -> Holder<T> throws never {
                Holder {}
            }

            implements Probe<T> {
                function same(self, t: reflect.Type) -> bool throws never {
                    reflect.Type.of<T>() == t
                }
            }
        }

        function main() -> string {
            own pkg = reflect.Package.compile({ "items.baml": \`
                class Item { value: string }
            \` })
            own item_type = pkg.get_class("root.Item").as_type()
            type Item = item_type;

            own holder = Holder<Item>.new()
            \`\${holder.same(item_type)}|\${holder.name()}\`
        }
    `
}

function source_10() -> string {
    `
        class Item {
            value: string,
        }

        interface Probe<Out> {
            function same(self, t: reflect.Type) -> bool throws never
        }

        class Holder<T> {
            function new() -> Holder<T> throws never {
                Holder {}
            }

            implements Probe<T> {
                function same(self, t: reflect.Type) -> bool throws never {
                    reflect.Type.of<T>() == t
                }
            }
        }

        function main() -> string {
            own pkg = reflect.Package.compile({ "items.baml": \`
                class Item { value: string }
            \` })
            own runtime_item = pkg.get_class("root.Item").as_type()
            // Binding it merges \`user.Item\` into this frame's overlay, which is
            // what every type materialized here from now on carries.
            type Shadow = runtime_item;
            own _shadow_holder = Holder<Shadow>.new()

            own holder = Holder<Item>.new()
            \`\${holder.same(reflect.Type.of<Item>())}|\${holder.same(runtime_item)}\`
        }
    `
}

function source_11() -> string {
    `
        interface Probe<Out> {
            function same(self, t: reflect.Type) -> bool throws never
        }

        class Holder<T> {
            function new() -> Holder<T> throws never {
                Holder {}
            }

            implements Probe<T> {
                function same(self, t: reflect.Type) -> bool throws never {
                    reflect.Type.of<T>() == t
                }
            }
        }

        function main() -> string {
            own first = reflect.Package.compile({ "a.baml": \`
                class Item { value: string }
            \` })
            own second = reflect.Package.compile({ "b.baml": \`
                class Item { value: string }
            \` })
            own first_item = first.get_class("root.Item").as_type()
            own second_item = second.get_class("root.Item").as_type()
            type First = first_item;
            type Second = second_item;

            own _first_holder = Holder<First>.new()
            own holder = Holder<Second>.new()
            // The holder's own declaration answers true — the slot carries its
            // head. The failure this guards is the SECOND value being \`true\`:
            // answering with a same-named foreign package's identity.
            \`\${holder.same(second_item)}|\${holder.same(first_item)}\`
        }
    `
}

function source_12() -> string {
    `
        interface Probe<Out> {
            function pair<M>(self, own: reflect.Type, method: reflect.Type) -> string throws never
        }

        class Holder<T> {
            function new() -> Holder<T> throws never {
                Holder {}
            }

            implements Probe<T> {
                function pair<M>(self, own: reflect.Type, method: reflect.Type) -> string throws never {
                    \`\${reflect.Type.of<T>() == own}|\${reflect.Type.of<M>() == method}|\${reflect.Type.of<T>() == method}\`
                }
            }
        }

        function main() -> string {
            own owner_type = reflect.Class.new("Owner", {
                "name": string.type(),
            }).as_type()
            own method_type = reflect.Class.new("Method", {
                "name": string.type(),
            }).as_type()
            type Owner = owner_type;
            type Method = method_type;

            Holder<Owner>.new().pair<Method>(owner_type, method_type)
        }
    `
}

function source_13() -> string {
    `
        interface Probe<Out> {
            function same(self, t: reflect.Type) -> bool throws never
        }

        class Holder<T> {
            function new() -> Holder<T> throws never {
                Holder {}
            }

            implements Probe<T> {
                function same(self, t: reflect.Type) -> bool throws never {
                    reflect.Type.of<T>() == t
                }
            }
        }

        function main() -> string {
            own choice = reflect.Enum.new("Choice", ["FIRST", "SECOND"]).as_type()
            own other = reflect.Enum.new("Choice", ["FIRST", "SECOND"]).as_type()
            type Choice = choice;

            own holder = Holder<Choice>.new()
            \`\${holder.same(choice)}|\${holder.same(other)}\`
        }
    `
}

function source_14() -> string {
    `
        global TestClient = openai.ResponsesClient.new(
            model = "gpt-4o-mini",
            api_key = "test-key",
            base_url = "http://localhost:1234",
        );

        function Render_spec<T>() -> ai.FunctionSpec<T> {
            ai.FunctionSpec<T> {
                spec_name: "Render",
                target_function: Render<T>,
                args: {},
                default_client: TestClient,
                toolbox: ai.tools.Toolbox.new([]),
                prompt_template: (output_format: ai.OutputFormat) -> {
                    own ctx = ai.internal.SpecCtx { _output_format: output_format };
                    ai.internal.assemble_llm_prompt([ctx.output_format()], [])
                },
            }
        }

        function Render<T>() -> T {
            Render_spec<T>().call()
        }

        function main() -> string {
            // \`next\` makes \`Item\` recursive, which forces the LLM schema to
            // hoist it under a *name* rather than inline its shape.
            own pkg = reflect.Package.compile({ "items.baml": \`
                class Item { value: string, next: Item? }
                function Items() -> Item[] { [Item { value: "bound", next: null }] }
            \` })
            own item_type = pkg.get_class("root.Item").as_type()
            type Item = item_type;

            // A diagnostic that has to name the type it rejected.
            own contract = pkg.get_function<() -> Item>("root.Items") catch (e) {
                reflect.errors.CompilationError => e.diagnostics[0].message,
                _ => "wrong error",
            }
            own diagnostic = if contract is string { contract } else { "no diagnostic" }

            // \`~~\` and not \`|\`: \`to_baml()\` and the LLM schema both spell a
            // union with \`|\`, so a \`|\` join could split *inside* a surface and
            // leave the assertions below silently comparing the wrong text.
            own schema = Render_spec<Item[]>().prompt()
            \`\${item_type.to_string()}~~\${item_type.to_baml()}~~\${schema}~~\${diagnostic}\`
        }
    `
}

function source_15() -> string {
    `
        function main() -> string {
            own first = reflect.Package.compile({ "a.baml": \`
                class Item { value: string }
                function Make() -> Item { Item { value: "a" } }
            \` })
            own second = reflect.Package.compile({ "b.baml": \`
                class Item { value: string }
            \` })
            type First = first.get_class("root.Item");
            type Second = second.get_class("root.Item");

            own make = first.get_function<() -> First>("root.Make")
            own value: unknown = make()
            own own = if value is First { "yes" } else { "no" }
            own foreign = if value is Second { "yes" } else { "no" }
            \`\${own}|\${foreign}\`
        }
    `
}

function source_16() -> string {
    `
        global TestClient = openai.ResponsesClient.new(
            model = "gpt-4o-mini",
            api_key = "test-key",
            base_url = "http://localhost:1234",
        );

        function Render_spec<T>() -> ai.FunctionSpec<T> {
            ai.FunctionSpec<T> {
                spec_name: "Render",
                target_function: Render<T>,
                args: {},
                default_client: TestClient,
                toolbox: ai.tools.Toolbox.new([]),
                prompt_template: (output_format: ai.OutputFormat) -> {
                    own ctx = ai.internal.SpecCtx { _output_format: output_format };
                    ai.internal.assemble_llm_prompt([ctx.output_format()], [])
                },
            }
        }

        function Render<T>() -> T {
            Render_spec<T>().call()
        }

        function main() -> string {
            // \`next\` makes each \`Item\` recursive, which forces the schema to
            // hoist it under a name rather than inline its shape.
            own first = reflect.Package.compile({ "a.baml": \`
                class Item { alpha: string, next: Item? }
            \` })
            own second = reflect.Package.compile({ "b.baml": \`
                class Item { beta: int, next: Item? }
            \` })
            type First = first.get_class("root.Item");
            type Second = second.get_class("root.Item");

            \`\${Render_spec<First[]>().prompt()}~\${Render_spec<Second[]>().prompt()}\`
        }
    `
}

test "scoped_type_binding_evaluates_once_types_contracts_and_leaves_as_unknown" {
    own result = root.mixed_phase1_support.call(source_1(), "root.main");
    assert.equal(root.mixed_phase1_support.bool_result(result), true)
}

test "type_bindings_work_in_lambdas_and_nested_shadowing_uses_distinct_slots" {
    own result = root.mixed_phase1_support.call(source_2(), "root.main");
    assert.equal(root.mixed_phase1_support.bool_result(result), true)
}

test "interface_impl_methods_keep_runtime_type_definitions" {
    own result = root.mixed_phase1_support.call(source_3(), "root.main");
    assert.equal(root.mixed_phase1_support.string_result(result), "RuntimeOutput|Pixel")
}

test "agent_run_parses_a_reflected_output_type" {
    own result = root.mixed_phase1_support.call(source_4(), "root.main");
    assert.equal(root.mixed_phase1_support.string_result(result), "Pixel|Pixel")
}

test "agent_runner_renders_reflected_output_schemas_on_the_wire" {
    own result = root.mixed_phase1_support.call(source_5(), "root.main");
    own prompts = root.mixed_phase1_support.string_result(result).split("~~");
    assert.equal(prompts.length(), 4);
    assert.contains(prompts[0], "minted_field");
    assert.contains(prompts[1], "PENDING");
    assert.contains(prompts[1], "RUNNING");
    assert.contains(prompts[2], "alpha_only");
    assert.contains(prompts[2], "beta_only");
    assert.contains(prompts[3], "compiled_field")
}

test "minted_type_identity_survives_interface_dispatch" {
    own result = root.mixed_phase1_support.call(source_6(), "root.main");
    assert.equal(root.mixed_phase1_support.string_result(result), "true|true|true")
}

test "interface_impl_methods_look_up_a_type_keyed_registry" {
    own result = root.mixed_phase1_support.call(source_7(), "root.main");
    assert.equal(root.mixed_phase1_support.string_result(result), "first|second")
}

test "dispatch_identity_separates_distinct_mints_and_leaves_static_generics_alone" {
    own result = root.mixed_phase1_support.call(source_8(), "root.main");
    assert.equal(root.mixed_phase1_support.string_result(result), "true|false|true|false")
}

test "runtime_package_declarations_keep_definitions_and_identity" {
    own result = root.mixed_phase1_support.call(source_9(), "root.main");
    assert.equal(root.mixed_phase1_support.string_result(result), "true|Item")
}

test "static_class_slots_are_not_answered_from_a_same_named_runtime_definition" {
    own result = root.mixed_phase1_support.call(source_10(), "root.main");
    assert.equal(root.mixed_phase1_support.string_result(result), "true|false")
}

test "same_named_declarations_from_two_packages_keep_separate_identities" {
    own result = root.mixed_phase1_support.call(source_11(), "root.main");
    assert.equal(root.mixed_phase1_support.string_result(result), "true|false")
}

test "dispatch_identity_covers_owner_and_method_slots_together" {
    own result = root.mixed_phase1_support.call(source_12(), "root.main");
    assert.equal(root.mixed_phase1_support.string_result(result), "true|true|false")
}

test "dispatch_identity_covers_a_runtime_enum_slot" {
    own result = root.mixed_phase1_support.call(source_13(), "root.main");
    assert.equal(root.mixed_phase1_support.string_result(result), "true|false")
}

test "a_package_declarations_identity_never_reaches_rendered_output" {
    own result = root.mixed_phase1_support.call(source_14(), "root.main");
    own rendered = root.mixed_phase1_support.string_result(result);
    assert.is_true(!rendered.includes("$dyn"));
    own parts = rendered.split("~~");
    assert.equal(parts.length(), 4);
    assert.equal(parts[0], "Item");
    assert.equal(parts[1], "class Item {\n  value: string\n  next: Item?\n}");
    assert.contains(parts[2], "Item");
    assert.contains(parts[2], "value");
    assert.contains(parts[3], "Item")
}

test "a_runtime_type_test_does_not_match_another_packages_same_named_class" {
    own result = root.mixed_phase1_support.call(source_15(), "root.main");
    assert.equal(root.mixed_phase1_support.string_result(result), "yes|no")
}

test "an_output_format_schema_describes_each_packages_own_class" {
    own result = root.mixed_phase1_support.call(source_16(), "root.main");
    own rendered = root.mixed_phase1_support.string_result(result);
    assert.is_true(!rendered.includes("$dyn"));
    own parts = rendered.split("~");
    assert.equal(parts.length(), 2);
    assert.contains(parts[0], "alpha");
    assert.is_true(!parts[0].includes("beta"));
    assert.contains(parts[1], "beta");
    assert.is_true(!parts[1].includes("alpha"))
}
