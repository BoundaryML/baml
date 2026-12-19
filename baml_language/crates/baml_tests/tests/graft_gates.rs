const GRAFT: &str = include_str!("../../bex_vm/src/package_reflect/graft.rs");
const REFLECT: &str = include_str!("../../bex_vm/src/package_reflect/reflect.rs");

#[test]
fn the_loader_never_resolves_by_rendered_name() {
    for needle in [
        "split_once",
        "\"user.",
        "object_by_name",
        "global_by_name",
        "package_name(",
        "dependency_named",
        "link_dynamic",
        "object_names",
        "global_names",
        "of_head(",
        "of_name(",
    ] {
        assert!(!GRAFT.contains(needle), "graft.rs mentions `{needle}`");
    }
}

#[test]
fn the_reflection_module_resolves_nothing_by_rendered_name() {
    for needle in [
        "split_once",
        "\"user.",
        "object_by_name",
        "global_by_name",
        "package_name(",
        "dependency_named",
        "link_dynamic",
        "object_names",
        "global_names",
    ] {
        assert!(!REFLECT.contains(needle), "reflect.rs mentions `{needle}`");
    }
}
