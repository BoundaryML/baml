// A package compiled against a `with_types` view keeps naming that view however
// a later compile mounts it: under another alias, or beside another package
// that already took the name.

class MsvLeft { text: string }
class MsvOther { text: string }

function msv_view(t: reflect.Type) -> reflect.Package throws unknown {
    reflect.Package.compile({ "empty.baml": "" }).with_types({ "Item": t })
}

function msv_maker(view: reflect.Package) -> reflect.Package throws unknown {
    reflect.Package.compile(
        { "p.baml": `function make() -> left.Item { left.Item { text: "made" } }` },
        packages = { "left": view },
    )
}

test "a view mounted under a second alias is still the one its user compiled against" {
    let view = msv_view(reflect.Type.of<MsvLeft>());
    let consumer = reflect.Package.compile(
        { "c.baml": `function run() -> string { let item: right.Item = p.make(); item.text }` },
        packages = { "p": msv_maker(view), "right": view },
    );
    assert.equal(consumer.get_function<() -> string>("root.run")(), "made")
}

test "another package under the view's old alias does not displace it" {
    let maker = msv_maker(msv_view(reflect.Type.of<MsvLeft>()));
    let consumer = reflect.Package.compile(
        { "c.baml": `function run() -> string { p.make().text }` },
        packages = { "left": msv_view(reflect.Type.of<MsvOther>()), "p": maker },
    );
    assert.equal(consumer.get_function<() -> string>("root.run")(), "made")
}
