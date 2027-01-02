// Lookups by name: `get_*` throws `reflect.errors.NotFound` on a miss,
// `find_*` returns `null`.

function rl_package() -> reflect.Package {
    reflect.Package.compile(
        {
            "main.baml": `
                class Foo { value: int }
                enum Color { Red }
                interface Shape {}
                function double(n: int) -> int { n * 2 }
            `,
        },
    )
}

class RlRecord {
    count: int,
    note: string?,
}

function rl_record() -> reflect.AnyClass {
    own value: reflect.AnyClass = RlRecord { count: 3, note: null } else {
        throw "RlRecord is a class"
    };
    value
}

test "get_class hit returns the class" {
    assert.equal(rl_package().get_class("Foo").to_string(), "Foo")
}

test "get_class miss throws NotFound" {
    own message = rl_package().get_class("Missing") catch (e) {
        reflect.errors.NotFound { message } => message,
    };
    assert.equal(message, "no class named Missing in this package")
}

test "find_class returns the class or null" {
    own pkg = rl_package();
    assert.not_null(pkg.find_class("Foo"));
    assert.equal(pkg.find_class("Missing"), null)
}

test "get_enum hit returns the enum" {
    assert.equal(rl_package().get_enum("Color").values()[0].name, "Red")
}

test "get_enum miss throws NotFound" {
    own message = rl_package().get_enum("Missing") catch (e) {
        reflect.errors.NotFound { message } => message,
    };
    assert.equal(message, "no enum named Missing in this package")
}

test "find_enum returns the enum or null" {
    own pkg = rl_package();
    assert.not_null(pkg.find_enum("Color"));
    assert.equal(pkg.find_enum("Missing"), null)
}

test "get_interface hit returns the interface" {
    assert.equal(rl_package().get_interface("Shape").to_string(), "Shape")
}

test "get_interface miss throws NotFound" {
    own message = rl_package().get_interface("Missing") catch (e) {
        reflect.errors.NotFound { message } => message,
    };
    assert.equal(message, "no interface named Missing in this package")
}

test "find_interface returns the interface or null" {
    own pkg = rl_package();
    assert.not_null(pkg.find_interface("Shape"));
    assert.equal(pkg.find_interface("Missing"), null)
}

test "get_function hit returns the function" {
    own double = rl_package().get_function<(int) -> int>("double");
    assert.equal(double(21), 42)
}

test "get_function miss throws NotFound" {
    own message = rl_package().get_function<(int) -> int>("missing") catch (e) {
        reflect.errors.NotFound { message } => message,
        reflect.errors.CompilationError => "CompilationError",
    };
    assert.equal(message, "no function named missing in this package")
}

test "find_function returns the function or null" {
    own pkg = rl_package();
    own double = pkg.find_function<(int) -> int>("double") ?? throw "double is exported";
    assert.equal(double(4), 8);
    assert.equal(pkg.find_function<(int) -> int>("missing"), null)
}

test "get_function signature mismatch throws CompilationError" {
    own outcome = rl_package().get_function<(string) -> int>("double") catch (e) {
        reflect.errors.CompilationError => "CompilationError",
        reflect.errors.NotFound => "NotFound",
    };
    assert.equal(outcome, "CompilationError")
}

test "find_function signature mismatch throws CompilationError" {
    own outcome = rl_package().find_function<(string) -> int>("double") catch (e) {
        reflect.errors.CompilationError => "CompilationError",
    };
    assert.equal(outcome, "CompilationError")
}

test "a name declared as another kind is a miss" {
    own pkg = rl_package();
    assert.equal(pkg.find_class("Color"), null);
    assert.equal(pkg.find_enum("Foo"), null);
    assert.equal(pkg.find_interface("Foo"), null);
    assert.equal(pkg.find_function<() -> int>("Foo"), null);
    own message = pkg.get_class("Color") catch (e) {
        reflect.errors.NotFound { message } => message,
    };
    assert.equal(message, "no class named Color in this package")
}

test "value get reads a field" {
    assert.equal(rl_record().get<int>("count"), 3)
}

test "value get on a missing field throws NotFound" {
    own message = rl_record().get<int>("missing") catch (e) {
        reflect.errors.NotFound { message } => message,
        reflect.errors.TypeMismatch => "TypeMismatch",
    };
    assert.equal(message, "no field named missing on reflect_lookups.RlRecord")
}

test "value get reads a null-valued nullable field as null" {
    assert.equal(rl_record().get<string?>("note"), null)
}

test "value get on a null-valued field with a non-null type throws TypeMismatch" {
    own outcome = rl_record().get<string>("note") catch (e) {
        reflect.errors.TypeMismatch => "TypeMismatch",
        reflect.errors.NotFound => "NotFound",
    };
    assert.equal(outcome, "TypeMismatch")
}

test "value find returns the field value or null" {
    own record = rl_record();
    assert.equal(record.find<int>("count"), 3);
    assert.equal(record.find<int>("missing"), null)
}

test "value get_field returns a bound field" {
    own record = rl_record();
    borrow field = record.get_field("count");
    assert.equal(field.name, "count");
    assert.equal(field.value<int>(), 3)
}

test "value get_field on a missing field throws NotFound" {
    own record = rl_record();
    own message = {
        borrow _ = record.get_field("missing");
        ""
    } catch (e) {
        reflect.errors.NotFound { message } => message,
    };
    assert.equal(message, "no field named missing on reflect_lookups.RlRecord")
}

test "value find_field returns the field or null" {
    own record = rl_record();
    assert.not_null(record.find_field("count"));
    assert.equal(record.find_field("missing"), null)
}
