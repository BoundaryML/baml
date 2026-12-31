//! Every part of a declaration can be read and changed.

/// Makes each declaration again from its parts, with all that is in it.
macro function again(item: ast.Item) -> ast.Item[] {
    match (item) {
        own i: ast.Interface => [
            i
                .with_name(i.name)
                .with_generics(i.generics)
                .with_parents(i.parents)
                .with_types(i.types)
                .with_fields(i.fields)
                .with_methods(i.methods),
        ],
        own i: ast.Implements => [
            i
                .with_interface_type(i.interface_type)
                .with_target(i.target)
                .with_generics(i.generics)
                .with_types(i.types)
                .with_links(i.links)
                .with_methods(i.methods),
        ],
        own t: ast.TypeAlias => [t.with_generics(t.generics).with_type(t.type)],
        own g: ast.Global => [g.with_type(g.type).with_value(g.value)],
        own t: ast.Test => [
            t
                .with_name(t.name)
                .with_runners(t.runners)
                .with_body(t.body),
        ],
        own f: ast.Function => [f.with_generics(f.generics)],
        _ => [item],
    }
}

/// Works on any declaration.
macro function described(item: ast.Item, text: string) -> ast.Item[] {
    match (item) {
        own f: ast.Function => [f.with_docs(text)],
        own c: ast.Class => [c.with_docs(text)],
        own e: ast.Enum => [e.with_docs(text)],
        own i: ast.Interface => [i.with_docs(text)],
        own i: ast.Implements => [i.with_docs(text)],
        own t: ast.TypeAlias => [t.with_docs(text)],
        own g: ast.Global => [g.with_docs(text)],
        own t: ast.Test => [t.with_docs(text)],
        own a: ast.AssocType => [a.with_docs(text)],
    }
}

#[described("An enum.")]
enum Color {
    Red,
    /// Not red.
    Blue,
}

interface Titled {
    title: string,
}

/// Something with pages.
#[described("An interface.")]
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

#[described("An implementation.")]
#[again]
implement<T> Counted for Shelved<T> {
    function count(self) -> int throws never {
        self.items.length()
    }
}

#[described("Generic.")]
#[again]
type Listed<T> = T[];

#[described("A constant.")]
#[again]
global START: int = 1;

#[described("Generic too.")]
#[again]
function first_in<T>(items: Listed<T>) -> T? throws never {
    items.at(0)
}

function read<R extends Readable<int>>(one: R) -> string {
    `${one.title}: ${one.shown(START)}`
}

test "declarations are the same with other docs and when they are made again" {
    own novel = Novel {
        name: "Emma",
        pages: ["a", "b"],
        length: 2,
    };
    assert.equal(read(novel), "Emma: 1 of 2");
    assert.equal(novel.page(1), "b");
    assert.equal(Shelved<int> { items: [1, 2, 3] }.count(), 3);
    assert.equal(first_in([4, 5]), 4);
    assert.equal(`${Color.Blue}`, "Blue");
}

#[again]
testset "tests with a runner" with testing.Sequential() {
    test "one of them" {
        assert.equal(START, 1);
    }
}

/// What an interface asks for, as text.
macro function described_parts(i: ast.Interface) -> ast.Item[] {
    own methods = i.methods.map((m) -> {
        own kind = if (m.body.to_string() == "") {
            "must"
        } else {
            "can"
        };
        `${kind} ${m.name}`
    });
    own lines = [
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
        ast.Global.new("PARTS", ast.Type.new("string[]"), ast.Expr.new("[]")).with_value(
            ast.Expr.new(baml.json.stringify(lines)),
        ),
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
macro function with_interface(c: ast.Class) -> ast.Item[] {
    own int_type = ast.Type.new("int");
    own name = `Any${c.name}`;
    own value = ast.Name.new("value");
    own self_param = ast.Param.new("self", null);
    own size =
        ast.Function.new("size", [self_param], int_type, null).with_throws(ast.Type.new("never"));
    own generic = ast.Generic.new("X", []).with_name("T").with_bounds([
        ast.Type.new("baml.ToString"),
    ]);
    own same = ast.Function.new(
        `same_${c.name}`,
        [ast.Param.new(value, ast.Type.new("T"))],
        ast.Type.new("T"),
        quote { $value },
    )
    .with_generics([generic]);
    own made = ast.Interface.new(name, [size])
        .with_generics([generic])
        .with_parents([ast.Type.new("Titled")])
        .with_types([ast.AssocType.new("Extra", null)])
        .with_fields([ast.Field.new("amount", int_type)]);
    own block = ast.Implements.new(ast.Type.new("Titled"), null, [
        size.with_body(quote { self.total }),
    ])
    .with_interface_type(ast.Type.new(`${name}<string>`))
    .with_types([ast.AssocType.new("Extra", int_type)])
    .with_links([
        ast.FieldLink.new("sum", "sum")
            .with_name("amount")
            .with_class_field("total")
            .with_docs("The total."),
    ]);
    own counted = ast.Implements.new(ast.Type.new("Counted"), null, [
        size.with_name("count").with_body(quote { self.total }),
    ])
    .with_target(ast.Type.new(c.name.to_string()));
    own tag = ast.Tag.new("old", []).with_name("sap.Alias").with_args([
        ast.TagArg.new("x", ast.Expr.new("1"))
            .with_name("name")
            .with_value(ast.Expr.new("\"sum\"")),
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
        ast.TypeAlias.new("ManyOf", ast.Type.new("T[]")).with_generics([ast.Generic.new("T", [])]),
        ast.Test.new("old", quote {
            assert.equal(1, 1);
        })
        .with_name("a made test with another name")
        .with_runners([ast.Expr.new("testing.Retry(2)")]),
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
    own bill = Bill {
        title: "Food",
        total: 4,
    };
    assert.equal(amount_of(bill), 8);
    assert.equal(bill.count(), 4);
    assert.equal(same_Bill("a"), "a");
    own many: ManyOf<int> = [1];
    assert.equal(many.length(), 1);
    assert.equal(
        sap.parse<Bill>("{\"title\": \"Food\", \"sum\": 4}").total,
        4,
    );
}

#[again]
class Crate {
    /// What is on it.
    mut name: string,
    size: int,

    #[again]
    function rename(mut self, own name: string) -> void {}

    #[again]
    function label(mut self, other: Crate) -> string lends { self.name, other } {
        self.name
    }

    function close(own self) -> int {
        self.size
    }
}

#[again]
class Lamp {
    implements baml.Drop {
        function drop(last self) -> void throws never {}
    }
}

test "a declaration keeps how it holds its values" {
    // Each type says all that the method does.
    own rename: (mut Crate, own string) -> void throws never = Crate.rename;
    own label: (mut crate: Crate, other: Crate) -> string lends { crate.name, other } throws never =
        Crate.label;
    own close: (own Crate) -> int throws never = Crate.close;
    own crate = Crate {
        name: "Fruit",
        size: 2,
    };
    rename(crate, "Bread");
    assert.equal(label(crate, crate), "Fruit");
    assert.equal(close(crate), 2);
}
