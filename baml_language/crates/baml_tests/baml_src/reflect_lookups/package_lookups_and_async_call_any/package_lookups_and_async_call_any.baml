// Lookups on the current (statically compiled) package by package-local
// name, and `reflect.call_any` on callees that spawn, sleep and await before
// returning or throwing.

class Item {
    label: string,
    count: int,
}

enum Priority {
    Low,
    High,
}

interface Named {
    function name(self) -> string throws never;
}

global APP_VERSION: string = "1.2.3";
global APP_COUNT: int = 42;

function async_compute(base: int, bonus: int = 5) -> int throws never {
    scope {
        own a = spawn {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(1));
            base * 2
        };
        own b = spawn {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(1));
            bonus + 1
        };
        await a + await b
    }
}

class AsyncErr {
    code: int,
}

function async_fail(code: int) -> int throws AsyncErr {
    own c = scope {
        own f = spawn {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(1));
            code + 10
        };
        await f
    };
    throw AsyncErr { code: c }
}

type AnyIntNever = reflect.AnyFunction<Returns = int, Throws = never>;

// The corpus is one package, so this namespace's items are
// `root.reflect_lookups.package_lookups_and_async_call_any.NAME` to it.
function own(name: string) -> string {
    "reflect_lookups.package_lookups_and_async_call_any." + name
}

function call_async_compute(own args: map<string, unknown>) -> int {
    own f = reflect.Package.current().find_function<AnyIntNever>(own("async_compute")) catch (e) {
        reflect.errors.CompilationError => null,
    };
    match (f) {
        null => -1,
        borrow g: reflect.SharedFunction<Returns = int, Throws = never> => g.call_dynamic(own args) catch (e) {
            reflect.InvalidArgumentError => -2,
            reflect.errors.CompilationError => -3,
        },
        _ => -4,
    }
}

function global_miss_is_not_found() -> bool {
    {
        own _ = reflect.Package.current().get_global<int>(own("MISSING_GLOBAL"));
        false
    } catch (e) {
        reflect.errors.NotFound => true,
        reflect.errors.TypeMismatch => false,
    }
}

function global_of_other_type_is_mismatch() -> bool {
    {
        own _ = reflect.Package.current().get_global<int>(own("APP_VERSION"));
        false
    } catch (e) {
        reflect.errors.TypeMismatch => true,
        reflect.errors.NotFound => false,
    }
}

test "find_class finds a class by local or root-qualified name" {
    own cur = reflect.Package.current();
    own rt = reflect.Package.root();
    assert.is_true(cur.find_class(own("Item")) != null)
    assert.is_true(rt.find_class("root." + own("Item")) != null)
    assert.equal(cur.find_class(own("NoSuchClass")), null)
    assert.is_true(cur.classes().has("root." + own("Item")))
}

test "find_enum and find_interface find declarations or return null" {
    own cur = reflect.Package.current();
    assert.is_true(cur.find_enum(own("Priority")) != null)
    assert.equal(cur.find_enum(own("NoSuchEnum")), null)
    assert.is_true(cur.enums().has("root." + own("Priority")))
    assert.is_true(cur.find_interface(own("Named")) != null)
    assert.equal(cur.find_interface(own("NoSuchInterface")), null)
    assert.is_true(cur.interfaces().has("root." + own("Named")))
}

test "a statically compiled package has no diagnostics" {
    assert.equal(reflect.Package.current().diagnostics().length(), 0)
}

test "globals are listed and looked up with their type" {
    own cur = reflect.Package.current();
    assert.is_true(cur.globals().has("root." + own("APP_VERSION")))
    assert.equal(cur.find_global<string>(own("APP_VERSION")), "1.2.3")
    assert.equal(cur.find_global<int>("root." + own("APP_COUNT")), 42)
    assert.equal(cur.find_global<int>(own("MISSING_GLOBAL")), null)
    assert.is_true(global_miss_is_not_found())
    assert.is_true(global_of_other_type_is_mismatch())
}

// 10 * 2 + (5 + 1): the omitted `bonus` takes its default.
test "call_any runs an async callee with a defaulted argument" {
    assert.equal(call_async_compute({ "base": 10 }), 26)
}

// 10 * 2 + (10 + 1)
test "call_any runs an async callee with an overridden argument" {
    assert.equal(call_async_compute({ "base": 10, "bonus": 10 }), 31)
}

// 7 + 10, thrown after an await.
test "call_any propagates a typed throw from an async callee" {
    own f: reflect.SharedFunction<Returns = int, Throws = AsyncErr> = async_fail;
    own code = f.call_dynamic({ "code": 7 }) catch (e) {
        AsyncErr { code } => code,
        reflect.InvalidArgumentError => -1,
        reflect.errors.CompilationError => -2,
    };
    assert.equal(code, 17)
}
