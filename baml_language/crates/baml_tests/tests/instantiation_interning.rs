use baml_tests::engine::compile_source;
use bex_vm_types::Object;

fn generic_function_indices_mentioning(
    program: &bex_vm_types::Program,
    fq_name: &str,
) -> Vec<usize> {
    let needle = baml_tests::engine::declared_type_tag(program, fq_name)
        .unwrap_or_else(|| panic!("`{fq_name}` should be declared"));
    let mut indices = Vec::new();
    for i in 0..program.objects.len() {
        if let Some(Object::GenericFunction(gf)) = program.objects.get(i) {
            let mut mentions = false;
            for arg in &gf.type_args {
                arg.visit_heads(&mut |head| {
                    if head.tag() == needle {
                        mentions = true;
                    }
                });
            }
            if mentions {
                indices.push(i);
            }
        }
    }
    indices
}

#[test]
fn concrete_instantiation_values_are_interned_and_distinct() {
    let program = compile_source(
        r#"
class Marker { id int }
class Other { id int }

function identity<T>(x: T) -> T { x }

// Two references to the SAME specialization. Compared with `==` so the
// bindings stay live through optimization.
function marker_pair() -> bool {
    let a = identity<Marker>;
    let b = identity<Marker>;
    a == b
}

// A DIFFERENT specialization.
function other_one() -> bool {
    let c = identity<Other>;
    c == c
}
"#,
    );

    let marker = generic_function_indices_mentioning(&program, "user.Marker");
    let other = generic_function_indices_mentioning(&program, "user.Other");

    assert_eq!(
        marker.len(),
        1,
        "two `identity<Marker>` references must intern to one pooled \
         Object::GenericFunction (pointer-stable identity), found indices {marker:?}"
    );
    assert_eq!(
        other.len(),
        1,
        "`identity<Other>` must be one pooled Object::GenericFunction, found indices {other:?}"
    );
    assert_ne!(
        marker[0], other[0],
        "distinct specializations (`identity<Marker>` vs `identity<Other>`) must be \
         distinct pooled objects"
    );
}
