// A `with_types` view is a package that re-exports its base and adds the
// given names. A consumer that mounts the base and the view together sees
// one declaration under both spellings; one that mounts the view alone
// reaches the base through it; the base's functions run in the base.

function base_package() -> reflect.Package throws unknown {
    reflect.Package.compile(
        {
            "base.baml": `
                class Item { value: int }

                function make(value: int) -> Item { Item { value: value } }

                function home() -> string {
                    reflect.Package.current().classes().keys().collect().join("|")
                }
            `,
        },
    )
}

test "a base and its view are one package to a consumer" {
    own base = base_package();
    own extra = reflect.Class.new("Extra", { "tag": string.type() });
    own view = base.with_types({ "Extra": extra });
    own consumer = reflect.Package.compile(
        {
            "consumer.baml": `
                function through(item: base.Item) -> app.Item { item }
                function back(item: app.Item) -> base.Item { item }
                function same() -> bool {
                    base.Item.type() == app.Item.type()
                }
                function tagged() -> app.Extra { app.Extra { tag: "t" } }
            `,
        },
        packages = { "base": base, "app": view },
    );
    own same = consumer.get_function<() -> bool>("root.same");
    assert.is_true(same());
    let type Item = base.get_class("root.Item");
    own through = consumer.get_function<(Item) -> Item>("root.through");
    own make = base.get_function<(int) -> Item>("root.make");
    own item = through(make(3));
    assert.equal(reflect.Type.of_value(item), reflect.Type.of<Item>());
    let type Extra = extra;
    own tagged = consumer.get_function<() -> Extra>("root.tagged");
    assert.equal(reflect.Type.of_value(tagged()), extra.as_type())
}

test "a view alone reaches its base, and the base's functions run in the base" {
    own base = base_package();
    own view = base.with_types({ "Extra": reflect.Class.new("Extra", { "tag": string.type() }) });
    own consumer = reflect.Package.compile(
        {
            "consumer.baml": `
                function build() -> app.Item { app.make(7) }
                function value(item: app.Item) -> int { item.value }
                function home() -> string { app.home() }
            `,
        },
        packages = { "app": view },
    );
    let type Item = base.get_class("root.Item");
    own build = consumer.get_function<() -> Item>("root.build");
    own item = build();
    assert.equal(reflect.Type.of_value(item), reflect.Type.of<Item>());
    own value = consumer.get_function<(Item) -> int>("root.value");
    assert.equal(value(item), 7);
    own home = consumer.get_function<() -> string>("root.home");
    assert.equal(home(), "root.Item");
    // The view answers for its base: the same function, the same class.
    own make = view.get_function<(int) -> Item>("root.make");
    assert.equal(reflect.Type.of_value(make(1)), reflect.Type.of<Item>());
    assert.equal(view.get_class("root.Item").as_type(), reflect.Type.of<Item>());
    assert.is_true(view.functions().get("root.make") != null)
}

test "a view of a view re-exports every layer" {
    own base = base_package();
    own first = base.with_types({ "First": reflect.Class.new("First", { "a": int.type() }) });
    own second = first.with_types({ "Second": reflect.Class.new("Second", { "b": int.type() }) });
    own consumer = reflect.Package.compile(
        {
            "consumer.baml": `
                function all() -> int {
                    let item = app.make(1);
                    let first = app.First { a: 2 };
                    let second = app.Second { b: 3 };
                    item.value + first.a + second.b
                }
            `,
        },
        packages = { "app": second },
    );
    own all = consumer.get_function<() -> int>("root.all");
    assert.equal(all(), 6)
}

test "a minted class reached through two views is one type" {
    own minted = reflect.Class.new("Minted", { "n": int.type() });
    own one = reflect.Package.compile({ "one.baml": "" }).with_types({ "Minted": minted });
    own two = reflect.Package.compile({ "two.baml": "" }).with_types({ "Minted": minted });
    own consumer = reflect.Package.compile(
        {
            "consumer.baml": `
                function across(value: one.Minted) -> two.Minted { value }
                function same() -> bool {
                    one.Minted.type() == two.Minted.type()
                }
            `,
        },
        packages = { "one": one, "two": two },
    );
    own same = consumer.get_function<() -> bool>("root.same");
    assert.is_true(same())
}

test "a renamed re-export is the same declaration" {
    own base = base_package();
    own view = base.with_types({ "Twin": base.get_class("root.Item") });
    own consumer = reflect.Package.compile(
        {
            "consumer.baml": `
                function same() -> bool {
                    app.Twin.type() == app.Item.type()
                }
                function twin() -> app.Twin { app.make(9) }
            `,
        },
        packages = { "app": view },
    );
    own same = consumer.get_function<() -> bool>("root.same");
    assert.is_true(same());
    assert.equal(
        view.get_class("root.Twin").as_type(),
        base.get_class("root.Item").as_type(),
    )
}

test "with_types declares an alias for a type that is not a bare declaration" {
    own base = base_package();
    own view = base.with_types({ "Ints": reflect.Type.of<int[]>() });
    own consumer = reflect.Package.compile(
        {
            "consumer.baml": `
                function total(values: app.Ints) -> int {
                    let sum = 0;
                    for (let v in values) { sum = sum + v }
                    sum
                }
            `,
        },
        packages = { "app": view },
    );
    own total = consumer.get_function<(int[]) -> int>("root.total");
    assert.equal(total([1, 2, 3]), 6);
    // An alias is not a class.
    assert.is_true(view.find_class("root.Ints") == null)
}

class HostRecord {
    name: string
}

test "with_types re-exports a class of the host program" {
    own base = base_package();
    own view = base.with_types({ "Record": HostRecord.type() });
    own consumer = reflect.Package.compile(
        {
            "consumer.baml": `
                function name(record: app.Record) -> string { record.name }
            `,
        },
        packages = { "app": view },
    );
    own name = consumer.get_function<(HostRecord) -> string>("root.name");
    assert.equal(name(HostRecord { name: "host" }), "host")
}
