//! Every part of a declaration can be read and changed.

/// Makes each declaration again from its parts, with all that is in it.
macro function again(item: baml.ast.Item) -> baml.ast.Item[] {
    match (item) {
        let i: baml.ast.Interface => [
            i
                .with_name(i.name)
                .with_generics(i.generics)
                .with_parents(i.parents)
                .with_types(i.types)
                .with_fields(i.fields)
                .with_methods(i.methods),
        ],
        let i: baml.ast.Implements => [
            i
                .with_interface_type(i.interface_type)
                .with_target(i.target)
                .with_generics(i.generics)
                .with_types(i.types)
                .with_links(i.links)
                .with_methods(i.methods),
        ],
        let t: baml.ast.TypeAlias => [t.with_generics(t.generics).with_type(t.type)],
        let l: baml.ast.Let => [l.with_type(l.type).with_value(l.value)],
        let t: baml.ast.Test => [
            t
                .with_name(t.name)
                .with_runners(t.runners)
                .with_body(t.body),
        ],
        let f: baml.ast.Function => [f.with_generics(f.generics)],
        _ => [item],
    }
}

interface Titled {
    title: string,
}

/// Something with pages.
#[again]
interface Readable<T extends baml.ToString> requires Titled {
    /// What a page is.
    type Page;
    type Mark extends baml.ToString = string;

    /// How many there are.
    size: int,

    function page(self, at: T) -> Self.Page throws never;

    function shown(self, at: T) -> string throws never {
        `${at} of ${self.size}`
    }
}

class Novel {
    name: string,
    pages: string[],
    length: int,

    #[again]
    implements Titled {
        /// The name is the title.
        title as name,
    }

    #[again]
    implements Readable<int> {
        type Page = string;
        type Mark = string;

        size as length,

        function page(self, at: int) -> string throws never {
            self.pages.at(at) ?? "none"
        }
    }
}

class Shelved<T> {
    items: T[],
}

interface Counted {
    function count(self) -> int throws never;
}

#[again]
implement<T> Counted for Shelved<T> {
    function count(self) -> int throws never {
        self.items.length()
    }
}

#[again]
type Listed<T> = T[];

#[again]
const START: int = 1;

#[again]
function first_in<T>(items: Listed<T>) -> T? throws never {
    items.at(0)
}

function read<R extends Readable<int>>(one: R) -> string {
    `${one.title}: ${one.shown(START)}`
}

test "declarations are the same when they are made again" {
    let novel = Novel {
        name: "Emma",
        pages: ["a", "b"],
        length: 2,
    };
    assert.equal(read(novel), "Emma: 1 of 2");
    assert.equal(novel.page(1), "b");
    assert.equal(Shelved<int> { items: [1, 2, 3] }.count(), 3);
    assert.equal(first_in([4, 5]), 4);
}

#[again]
testset "tests with a runner" with testing.Sequential() {
    test "one of them" {
        assert.equal(START, 1);
    }
}

/// What an interface asks for, as text.
macro function described_parts(i: baml.ast.Interface) -> baml.ast.Item[] {
    let methods = i.methods.map((m) -> {
        let kind = if (m.body.to_string() == "") {
            "must"
        } else {
            "can"
        };
        `${kind} ${m.name}`
    });
    let lines = [
        i.generics
            .map((g) -> { `${g.name}: ${g.bounds.join(" & ")}` })
            .join(", "),
        i.parents.join(", "),
        i.types
            .map((t) -> { `${t.name} ${t.bound ?? "-"} ${t.type ?? "-"}` })
            .join(", "),
        i.fields.map((f) -> { `${f.name} ${f.type}` }).join(", "),
        methods.join(", "),
    ];
    [
        i,
        baml.ast.Let.new(
            "PARTS",
            baml.ast.Type.new("string[]"),
            baml.ast.Expr.new("[]"),
        )
        .with_value(baml.ast.Expr.new(baml.json.stringify(lines))),
    ]
}

#[described_parts]
interface Stored<K extends baml.ToString & baml.ops.Equals> requires Titled, Counted {
    type Item extends baml.ToString;
    type Error = string;

    key: K,

    function load(self) -> Self.Item throws never;

    function reload(self) -> Self.Item throws never {
        self.load()
    }
}

test "the parts of an interface can be read" {
    assert.equal(PARTS, [
        "K: baml.ToString & baml.ops.Equals",
        "Titled, Counted",
        "Item baml.ToString -, Error - string",
        "key K",
        "must load, can reload",
    ]);
}

/// Makes an interface with all that the class has, and implements it.
macro function with_interface(c: baml.ast.Class) -> baml.ast.Item[] {
    let int_type = baml.ast.Type.new("int");
    let name = `Any${c.name}`;
    let value = baml.ast.Name.new("value");
    let self_param = baml.ast.Param.new("self", null);
    let size = baml.ast.Function.new("size", [self_param], int_type, null).with_throws(
        baml.ast.Type.new("never"),
    );
    let generic = baml.ast.Generic.new("X", []).with_name("T").with_bounds([
        baml.ast.Type.new("baml.ToString"),
    ]);
    let same = baml.ast.Function.new(
        `same_${c.name}`,
        [baml.ast.Param.new(value, baml.ast.Type.new("T"))],
        baml.ast.Type.new("T"),
        quote { $value },
    )
    .with_generics([generic]);
    let made = baml.ast.Interface.new(name, [size])
        .with_generics([generic])
        .with_parents([baml.ast.Type.new("Titled")])
        .with_types([baml.ast.AssocType.new("Extra", null)])
        .with_fields([baml.ast.Field.new("amount", int_type)]);
    let block = baml.ast.Implements.new(baml.ast.Type.new("Titled"), null, [
        size.with_body(quote { self.total }),
    ])
    .with_interface_type(baml.ast.Type.new(`${name}<string>`))
    .with_types([baml.ast.AssocType.new("Extra", int_type)])
    .with_links([
        baml.ast.FieldLink.new("sum", "sum")
            .with_name("amount")
            .with_class_field("total")
            .with_docs("The total."),
    ]);
    let counted = baml.ast.Implements.new(baml.ast.Type.new("Counted"), null, [
        size.with_name("count").with_body(quote { self.total }),
    ])
    .with_target(baml.ast.Type.new(c.name.to_string()));
    let tag = baml.ast.Tag.new("old", [])
        .with_name("sap.Alias")
        .with_args([
            baml.ast.TagArg.new("x", baml.ast.Expr.new("1"))
                .with_name("name")
                .with_value(baml.ast.Expr.new("\"sum\"")),
        ]);
    [
        c.with_implements([...c.implements, block]).with_fields(
            c.fields.map((f) -> {
                if (f.name.to_string() == "total") {
                    f.with_tags([tag])
                } else {
                    f
                }
            }),
        ),
        made,
        same,
        counted,
        baml.ast.TypeAlias.new("ManyOf", baml.ast.Type.new("T[]")).with_generics([
            baml.ast.Generic.new("T", []),
        ]),
        baml.ast.Test.new("old", quote {
            assert.equal(1, 1);
        })
        .with_name("a made test with another name")
        .with_runners([baml.ast.Expr.new("testing.Retry(2)")]),
    ]
}

#[with_interface]
class Bill {
    title: string,
    total: int,

    implements Titled {}
}

function amount_of<B extends AnyBill<string>>(bill: B) -> int {
    bill.amount + bill.size()
}

test "a macro can make an interface and what implements it" {
    let bill = Bill {
        title: "Food",
        total: 4,
    };
    assert.equal(amount_of(bill), 8);
    assert.equal(bill.count(), 4);
    assert.equal(same_Bill("a"), "a");
    let many: ManyOf<int> = [1];
    assert.equal(many.length(), 1);
    assert.equal(
        sap.parse<Bill>("{\"title\": \"Food\", \"sum\": 4}").total,
        4,
    );
}
