// Registering interface witnesses on a runtime class (`reflect.Class.new`,
// `reflect.Class.builder`) is judged as one batch against the rules that
// already exist: a witness a static blanket already covers is an overlap, not
// a silent shadow. The published rules then live exactly as long as the class.

interface DirGate {}

interface DirPick {}

interface DirChoice<T> {
    type Item;
}

implement<T extends DirGate> DirPick for T {}

test "dynamic_registration_rejects_blanket_activated_by_same_batch" {
    for (
        borrow batch in [
            [
                reflect.Interface.implementation<DirGate>(),
                reflect.Interface.implementation<DirPick>(),
            ],
            [
                reflect.Interface.implementation<DirPick>(),
                reflect.Interface.implementation<DirGate>(),
            ],
        ]
    ) {
        own rejected = {
            reflect.Class.new("Adapter", {}, implementations = batch);
            false
        } catch (e) {
            reflect.errors.CompilationError => {
                e
                    .diagnostics[0]
                    .message.includes("overlapping implementations")
            },
        };
        assert.is_true(rejected);
    }
}

test "dynamic_registration_associated_outputs_do_not_disambiguate" {
    own rejected = {
        reflect.Class.new("Adapter", {}, implementations = [
            reflect.Interface.implementation<DirChoice<int, Item = int>>(),
            reflect.Interface.implementation<DirChoice<int, Item = string>>(),
        ]);
        false
    } catch (e) {
        reflect.errors.CompilationError => {
            e
                .diagnostics[0]
                .message.includes("overlapping implementations")
        },
    };
    assert.is_true(rejected);
}

test "dynamic_registration_distinct_inputs_and_inapplicable_blanket_are_allowed" {
    own adapter = reflect.Class.new("Adapter", {}, implementations = [
        reflect.Interface.implementation<DirPick>(),
        reflect.Interface.implementation<DirChoice<int, Item = int>>(),
        reflect.Interface.implementation<DirChoice<string, Item = string>>(),
    ])
    .as_type();
    assert.is_true(adapter.implements(reflect.Type.of<DirPick>()));
    assert.is_true(
        adapter.implements(reflect.Type.of<DirChoice<int, Item = int>>()),
    );
    assert.is_true(
        adapter.implements(reflect.Type.of<DirChoice<string, Item = string>>()),
    );
    assert.is_true(!adapter.implements(reflect.Type.of<DirGate>()));
}

test "dynamic_registration_rejected_batch_leaves_builder_retryable" {
    own builder = reflect.Class.builder("Adapter");
    own pending = builder.type();
    own rejected = {
        builder.build(implementations = [
            reflect.Interface.implementation<DirGate>(),
            reflect.Interface.implementation<DirPick>(),
        ]);
        false
    } catch (e) {
        reflect.errors.CompilationError => {
            e
                .diagnostics[0]
                .message.includes("overlapping implementations")
        },
    };
    assert.is_true(rejected);
    assert.is_true(pending.resolved() == null);
    own built = builder
        .build(implementations = [
            reflect.Interface.implementation<DirPick>(),
        ])
        .as_type();
    assert.equal(pending.resolved(), built);
    assert.is_true(built.implements(reflect.Type.of<DirPick>()));
}

interface DirGreeter {
    function greet(self) -> string throws never {
        "hello"
    }
}

// Returns only an instance: the class and its witness rules stay reachable
// through the instance alone, never through a type value the caller holds.
function dir_greeter_instance() -> DirGreeter {
    own adapter = reflect.Class.new("Adapter", {}, implementations = [
        reflect.Interface.implementation<DirGreeter>(),
    ]);
    let type Adapter = adapter;
    own instance: Adapter = baml.json.to<Adapter>({});
    match (own instance) {
        own greeter: DirGreeter => greeter,
        _ => throw "the witnessed class does not implement DirGreeter",
    }
}

test "dynamic_registration_rules_survive_collection_with_only_an_instance_rooted" {
    own greeter = dir_greeter_instance();
    baml.sys.collect_garbage();
    assert.equal(greeter.greet(), "hello");
}
