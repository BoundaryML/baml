use baml_tests::{
    baml_test,
    engine::{OptLevel, compile_source_with_opt, try_call_by_name},
};
use bex_engine::BexExternalValue;
use bex_vm_types::Object;

const SOURCE: &str = r#"
interface Greeter {
    function greet(self) -> string throws never {
        "default"
    }
}

class Adopts {
    implements Greeter {}
}

class Overrides {
    implements Greeter {
        function greet(self) -> string throws never { "override" }
    }
}

implement Greeter for int {
    function greet(self) -> string throws never { "int" }
}

function call_virtual(g: Greeter) -> string throws never {
    g.greet()
}

function main() -> string throws never {
    let a: Greeter = Adopts {};
    let b = Overrides {};
    let n: int = 5;
    `${call_virtual(a)}|${b.greet()}|${n.greet()}`
}
"#;

const BODY_SPELLINGS: [&str; 3] = [
    "user.Greeter.greet",
    "user.<(user.Overrides as user.Greeter)>.greet",
    "user.<(int as user.Greeter)>.greet",
];

#[test]
fn interface_bodies_are_pooled_and_slotted_but_in_no_name_map() {
    let program = compile_source_with_opt(SOURCE, OptLevel::One);

    for spelling in BODY_SPELLINGS {
        let (object_index, function) = program
            .objects
            .iter()
            .enumerate()
            .find_map(|(idx, obj)| match obj {
                Object::Function(f)
                    if program.function_name(bex_vm_types::ObjectIndex::from_raw(idx))
                        == Some(spelling.to_string()) =>
                {
                    Some((idx, f))
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("`{spelling}` has no pooled function object"));
        assert!(
            function.is_interface_body(),
            "`{spelling}` must be an interface body"
        );
        assert!(
            program.globals.contains(&bex_vm_types::ConstValue::Object(
                bex_vm_types::ObjectIndex::from_raw(object_index)
            )),
            "`{spelling}`'s function object must own a global slot"
        );
        assert!(
            !program.rendered_callables().contains_key(spelling),
            "`{spelling}` leaked into the rendered callables"
        );
    }

    let main = program.rendered_callables()["user.main"];
    assert!(
        matches!(program.globals[main.slot.raw()], bex_vm_types::ConstValue::Object(object) if object == main.object),
        "`user.main`'s cell holds it"
    );
}

#[test]
fn an_impl_body_is_spelled_once_by_mir_and_the_runtime() {
    use baml_compiler2_hir::{contributions::Definition, item_data};
    use baml_db::{CheckedWorld, OptLevel};
    use baml_tests::engine::{TestDbExt, db_with_root};

    let root_path = std::path::Path::new("/anonymity/spelling");
    let mut db = db_with_root(root_path);
    let file = db.file("/anonymity/spelling/main.baml", SOURCE);
    let program = CheckedWorld::collect(&db, file.source_root(&db))
        .expect("the world checks")
        .compile(OptLevel::One)
        .expect("compiles");
    let runtime_names: Vec<String> = (0..program.objects.len())
        .filter_map(|index| program.function_name(bex_vm_types::ObjectIndex::from_raw(index)))
        .collect();
    let mut checked = 0;
    for &block in item_data::file_impls(&db, file) {
        for &method in &item_data::impl_block_data(&db, block).methods {
            let mir =
                baml_compiler2_mir::definition_display_name(&db, Definition::Function(method));
            assert!(
                runtime_names.contains(&mir),
                "MIR spells `{mir}`, which no loaded function renders as; loaded: {runtime_names:?}"
            );
            checked += 1;
        }
    }
    assert_eq!(checked, 2, "both provided `greet` bodies were compared");
}

#[tokio::test]
async fn bodies_dispatch_through_every_road_but_resolve_by_no_name() {
    let output = baml_test!(SOURCE);
    match output.result.expect("main should run") {
        BexExternalValue::String(s) => {
            assert_eq!(&*s, "default|override|int");
        }
        other => panic!("expected String, got {other:?}"),
    }

    for name in BODY_SPELLINGS {
        let program = compile_source_with_opt(SOURCE, OptLevel::One);
        let result = try_call_by_name(program, name).await;
        assert!(
            matches!(
                result,
                Err(bex_engine::EngineError::FunctionNotFound { .. })
            ),
            "`{name}` must not be engine-callable; got {result:?}"
        );
    }
}
