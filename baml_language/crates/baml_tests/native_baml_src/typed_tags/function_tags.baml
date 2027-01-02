// End-to-end runtime tests for typed `@` tags on functions, read back through
// `reflect.signature(f)`: free functions, methods, defaults, impl methods,
// generics, and what has no tags.

class Route {
    path: string,
    mut verbs: string[],

    implements reflect.Tag {}
    implements reflect.FunctionTag {
        function build_tag(path: string = "/", verbs: string[] = ["GET"]) -> Self throws never {
            Route {
                path: path,
                verbs: verbs.clone(),
            }
        }
    }
}

class Audited {
    implements reflect.Tag {}
    implements reflect.FunctionTag {
        function build_tag() -> Self throws never {
            Audited {}
        }
    }
}

function route_path(f: reflect.AnyFunction) -> string throws never {
    own route = reflect.signature(f).tag<Route>();
    if (route == null) {
        return "<none>";
    }
    route.path
}

/// Lists users.
@Route(path = "/users", verbs = ["GET", "HEAD"])
@Audited
function list_users(limit: int, path: string = "param") -> string {
    path
}

@Route
function defaulted_route() -> int {
    1
}

function untagged() -> int {
    1
}

@Route(path = "/generic")
function identity_of<T>(own value: T) -> T {
    value
}

interface Greets {
    @Route(path = "/default")
    function greet(self) -> string throws never {
        "default"
    }
    function named(self) -> string throws never;
}

class Handler {
    prefix: string,

    @Route(path = "/method")
    function handle(self, input: string) -> string {
        self.prefix + input
    }

    @Route(path = "/static")
    function make() -> Handler {
        Handler { prefix: "made" }
    }

    implements Greets {
        @Route(path = "/impl")
        function named(self) -> string throws never {
            self.prefix
        }
    }
}

test "function tags are read through its signature" {
    own sig = reflect.signature(list_users);
    assert.equal(sig.name, "list_users");
    assert.equal(sig.docstring, "Lists users.");
    assert.equal(sig.has_tag<Route>(), true);
    assert.equal(sig.has_tag<Audited>(), true);

    own route = sig.tag<Route>();
    if (route == null) {
        baml.sys.panic("expected Route on list_users");
    }
    assert.equal(route.path, "/users");
    assert.equal(route.verbs, ["GET", "HEAD"]);

    own tags = sig.tags();
    assert.equal(tags.length(), 2);
    own order = match (tags[0]) {
        borrow r: Route => r.path,
        _ => "wrong",
    };
    assert.equal(order, "/users");
    own second = match (tags[1]) {
        borrow a: Audited => true,
        _ => false,
    };
    assert.equal(second, true);

    // Tags do not change the function.
    assert.equal(list_users(1), "param");
}

test "function tag arguments default" {
    own route = reflect.signature(defaulted_route).tag<Route>();
    if (route == null) {
        baml.sys.panic("expected Route on defaulted_route");
    }
    assert.equal(route.path, "/");
    assert.equal(route.verbs, ["GET"]);
}

test "each function tag read is a fresh instance" {
    own sig = reflect.signature(list_users);
    own first = sig.tag<Route>();
    if (first == null) {
        baml.sys.panic("expected Route");
    }
    first.verbs.push("POST");
    own again = sig.tag<Route>();
    if (again == null) {
        baml.sys.panic("expected Route");
    }
    assert.equal(again.verbs, ["GET", "HEAD"]);
}

test "functions without tags have none" {
    own sig = reflect.signature(untagged);
    assert.equal(sig.has_tag<Route>(), false);
    assert.equal(sig.tag<Route>(), null);
    assert.equal(sig.tags().length(), 0);

    own captured = 2;
    own lambda = reflect.signature((x: int) -> int { x + captured });
    assert.equal(lambda.has_tag<Route>(), false);
    assert.equal(lambda.tag<Route>(), null);
    assert.equal(lambda.tags().length(), 0);

    own manual = reflect.Signature {
        args: [],
        opts: {},
        returns: int.type(),
        errors: reflect.Type.of<never>(),
    };
    assert.equal(manual.has_tag<Route>(), false);
    assert.equal(manual.tags().length(), 0);
}

test "methods and generic functions carry tags" {
    own handler = Handler { prefix: "p" };
    assert.equal(route_path(handler.handle), "/method");
    assert.equal(route_path(Handler.make), "/static");
    assert.equal(route_path(identity_of<int>), "/generic");
    assert.equal(route_path(handler.greet), "/default");
    assert.equal(route_path(handler.named), "/impl");
}

test "a method bound through an interface value carries its own tags" {
    own greets: Greets = Handler { prefix: "p" };
    assert.equal(route_path(greets.greet), "/default");
    assert.equal(route_path(greets.named), "/impl");
}

test "scion reflect.Package.compile preserves function tags" {
    own dyn_pkg = reflect.Package.compile(
        { "dyn.baml": `
            class LocalTag {
                note: string,
                implements reflect.Tag {}
                implements reflect.FunctionTag {
                    function build_tag(note: string = "") -> Self throws never {
                        LocalTag { note: note }
                    }
                }
            }

            @host.typed_tags.Route(path = "/dyn")
            @LocalTag(note = "local")
            function dyn_handler(x: int) -> int {
                x + 1
            }

            function dyn_note() -> string {
                own tag = reflect.signature(dyn_handler).tag<LocalTag>();
                if (tag == null) {
                    return "<none>";
                }
                tag.note
            }
        ` },
        packages = { "host": reflect.Package.current() },
    );
    own handler = dyn_pkg.get_function<(x: int) -> int>("root.dyn_handler");
    assert.equal(handler(1), 2);
    assert.equal(route_path(handler), "/dyn");
    assert.equal(reflect.signature(handler).tags().length(), 2);
    own note = dyn_pkg.get_function<() -> string>("root.dyn_note");
    assert.equal(note(), "local");
}

test "signatures of one function are equal" {
    assert.equal(
        reflect.signature(list_users) == reflect.signature(list_users),
        true,
    );
    own first = Handler { prefix: "a" };
    own second = Handler { prefix: "b" };
    assert.equal(
        reflect.signature(first.handle) == reflect.signature(second.handle),
        true,
    );
    // As they were before functions had tags: a signature is its contents.
    own left = reflect.signature((x: int) -> int { x });
    own right = reflect.signature((x: int) -> int { x });
    assert.equal(left == right, true);
}
