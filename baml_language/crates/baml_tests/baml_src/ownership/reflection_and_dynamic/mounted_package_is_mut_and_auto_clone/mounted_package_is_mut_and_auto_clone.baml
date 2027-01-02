class Box {
    mut x: int,
    label: string,
    implements baml.Clone {}
}

function run_case() -> string throws unknown {
    own host_pkg = reflect.Package.current();
    own dyn_pkg = reflect.Package.compile(
        { "mod.baml": `
            function bump_and_clone(mut b: host.ownership.reflection_and_dynamic.mounted_package_is_mut_and_auto_clone.Box) -> string throws never {
                b.x += 5;
                own copy = b.clone();
                copy.x += 100;
                b.label + ":" + b.x.to_string() + ":" + copy.x.to_string()
            }
        ` },
        packages = { "host": host_pkg },
    );

    own f = dyn_pkg.get_function<(mut Box) -> string>("root.bump_and_clone");
    own b = Box { x: 10, label: "ok" };
    own res = f(mut b);
    res + "|" + b.x.to_string()
}

test "mounted_package_is_mut_and_auto_clone" {
    assert.equal(run_case(), "ok:15:115|15")
}
