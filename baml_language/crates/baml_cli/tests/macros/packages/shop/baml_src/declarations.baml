//! Every part of a declaration can be read and changed.

/// Makes each declaration again from its parts, with all that is in it.
macro function again(item: ast.Item) -> ast.Item[] {
    match (item) {
        borrow i: ast.Interface => [
            i
                .with_name(i.name)
                .with_generics(i.generics)
                .with_parents(i.parents)
                .with_types(i.types)
                .with_fields(i.fields)
                .with_methods(i.methods),
        ],
        borrow i: ast.Implements => [
            i
                .with_interface_type(i.interface_type)
                .with_target(i.target)
                .with_generics(i.generics)
                .with_types(i.types)
                .with_links(i.links)
                .with_methods(i.methods),
        ],
        borrow t: ast.TypeAlias => [t.with_generics(t.generics).with_type(t.type)],
        borrow l: ast.Let => [l.with_type(l.type).with_value(l.value)],
        borrow t: ast.Test => [
            t
                .with_name(t.name)
                .with_runners(t.runners)
                .with_body(t.body),
        ],
        borrow f: ast.Function => [f.with_generics(f.generics)],
        borrow c: ast.Class => [c.clone()],
        borrow e: ast.Enum => [e.clone()],
        borrow a: ast.AssocType => [a.clone()],
    }
}

/// Works on any declaration.
macro function described(item: ast.Item, text: string) -> ast.Item[] {
    match (item) {
        borrow f: ast.Function => [f.with_docs(text)],
        borrow c: ast.Class => [c.with_docs(text)],
        borrow e: ast.Enum => [e.with_docs(text)],
        borrow i: ast.Interface => [i.with_docs(text)],
        borrow i: ast.Implements => [i.with_docs(text)],
        borrow t: ast.TypeAlias => [t.with_docs(text)],
        borrow l: ast.Let => [l.with_docs(text)],
        borrow t: ast.Test => [t.with_docs(text)],
        borrow a: ast.AssocType => [a.with_docs(text)],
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
const START: int = 1;

#[described("Generic too.")]
#[again]
function first_in<T>(own items: Listed<T>) -> T? throws never {
    match (own items) {
        [own first, ..] => first,
        _ => null,
    }
}

function read<R extends Readable<int>>(one: R) -> string {
    `${one.title}: ${one.shown(START)}`
}

test "declarations are the same with other docs and when they are made again" {
    let novel = Novel {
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
        i.clone(),
        ast.Let.new("PARTS", ast.Type.new("string[]"), ast.Expr.new("[]")).with_value(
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
    let int_type = ast.Type.new("int");
    let name = `Any${c.name}`;
    let value = ast.Name.new("value");
    let self_param = ast.Param.new("self", null);
    let size =
        ast.Function.new("size", [self_param], int_type, null).with_throws(ast.Type.new("never"));
    let generic = ast.Generic.new("X", []).with_name("T").with_bounds([
        ast.Type.new("baml.ToString"),
        ast.Type.new("baml.Clone"),
    ]);
    let same = ast.Function.new(
        `same_${c.name}`,
        [ast.Param.new(value, ast.Type.new("T"))],
        ast.Type.new("T"),
        quote { $value.clone() },
    )
    .with_generics([generic]);
    let made = ast.Interface.new(name, [size])
        .with_generics([generic])
        .with_parents([ast.Type.new("Titled")])
        .with_types([ast.AssocType.new("Extra", null)])
        .with_fields([ast.Field.new("amount", int_type)]);
    let block = ast.Implements.new(ast.Type.new("Titled"), null, [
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
    let counted = ast.Implements.new(ast.Type.new("Counted"), null, [
        size.with_name("count").with_body(quote { self.total }),
    ])
    .with_target(ast.Type.new(c.name.to_string()));
    let tag = ast.Tag.new("old", []).with_name("sap.Alias").with_args([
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
                    f.clone()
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
