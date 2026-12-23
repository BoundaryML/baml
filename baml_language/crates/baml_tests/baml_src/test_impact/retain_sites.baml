// `TestRegistry.retain_sites`, which `baml test --since REV --incremental` uses to keep
// only the selected test declarations. Whatever the selection did not
// analyze must survive it.

function retained_names(sites: string[], known: string[]?) -> string[] {
    let c = testing.TestCollector.new("root");
    c.register_test("no site", () -> void { null }, null);
    c.register_test_at("root", "selected", () -> void { null }, null, "a.baml#0");
    c.register_test_at("root", "not selected", () -> void { null }, null, "a.baml#1");
    c.register_test_at("root", "not analyzed", () -> void { null }, null, "b.baml#0");
    let registry = testing.TestRegistry.new(c);
    registry.retain_sites(sites, known);
    let names: string[] = [];
    for (let t in registry.collector.tests) {
        names.push(t.name);
    }
    names
}

test "retain_sites keeps the selected sites and every site it did not analyze" {
    assert.equal(retained_names(["a.baml#0"], ["a.baml#0", "a.baml#1"]), [
        "root::no site",
        "root::selected",
        "root::not analyzed",
    ])
}

test "retain_sites keeps nothing when nothing changed" {
    assert.equal(retained_names([], null), [])
}
