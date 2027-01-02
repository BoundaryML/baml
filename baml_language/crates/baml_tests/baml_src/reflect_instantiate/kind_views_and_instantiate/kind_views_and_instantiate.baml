// Every kind view (`as_class`, `as_enum`, ...) round-trips to its type;
// class and enum views expose fields, values and schema metadata;
// `Class.instantiate`, `Class.get_field`, `reflect.AnyClass`, `Enum` lookups
// and the `Union`/`Literal`/`Map`/`Tuple` constructors accept good input and
// reject bad input with the documented error.

/// Primary color enum.
enum Color {
    /// Crimson shade.
    @sap.Alias(name = "r")
    @sap.Description(text = "red color")
    Red,
    @sap.Skip
    Green,
    Blue,
}

/// A person record.
class Person {
    /// Full legal name.
    @sap.Alias(name = "full_name")
    @sap.Description(text = "person name")
    name: string,
    note: string?,
    tags: string[],
    @sap.Skip
    secret: int,
}

class Box<T> {
    value: T,
}

interface Named {
    function label(self) -> string throws never;
}

type IntToStr = (x: int) -> string throws never

function greet(who: string, times: int = 1) -> string throws never {
    who
}

test "class and enum views round-trip and are named like their type" {
    own cls = reflect.Type.of<Person>().as_class() ?? throw "class";
    assert.is_true(cls.as_type() == reflect.Type.of<Person>())
    assert.equal(cls.name(), "reflect_instantiate.kind_views_and_instantiate.Person")
    own en = reflect.Type.of<Color>().as_enum() ?? throw "enum";
    assert.is_true(en.as_type() == reflect.Type.of<Color>())
    assert.equal(en.name(), "reflect_instantiate.kind_views_and_instantiate.Color")
}

test "union, literal, interface and primitive views round-trip" {
    own uni = reflect.Type.of<int | string>().as_union() ?? throw "union";
    assert.is_true(uni.as_type() == reflect.Type.of<int | string>())
    assert.equal(uni.member_types().length(), 2)
    own lit = reflect.Type.of<"ok">().as_literal() ?? throw "literal";
    assert.is_true(lit.as_type() == reflect.Type.of<"ok">())
    assert.equal(lit.value(), "ok")
    own iface = reflect.Type.of<Named>().as_interface() ?? throw "interface";
    assert.is_true(iface.as_type() == reflect.Type.of<Named>())
    own prim = reflect.Type.of<int>().as_primitive() ?? throw "primitive";
    assert.is_true(prim.as_type() == reflect.Type.of<int>())
}

test "array, map, function and tuple views expose their parts" {
    own arr = reflect.Type.of<int[]>().as_array() ?? throw "array";
    assert.is_true(arr.element_type() == reflect.Type.of<int>())
    own mp = reflect.Type.of<map<string, int>>().as_map() ?? throw "map";
    assert.is_true(mp.key_type() == reflect.Type.of<string>())
    assert.is_true(mp.value_type() == reflect.Type.of<int>())
    own f = reflect.Type.of<IntToStr>().as_function() ?? throw "function";
    assert.equal(f.params().length(), 1)
    assert.is_true(f.params()[0].type == reflect.Type.of<int>())
    assert.is_true(f.return_type() == reflect.Type.of<string>())
    own tup = reflect.Type.of<(int, bool)>().as_tuple() ?? throw "tuple";
    assert.equal(tup.element_types().length(), 2)
    assert.is_true(tup.element_types()[0] == reflect.Type.of<int>())
    assert.is_true(tup.element_types()[1] == reflect.Type.of<bool>())
}

test "class fields carry types and schema metadata" {
    own cls = reflect.Type.of<Person>().as_class() ?? throw "class";
    own fields = cls.fields();
    assert.equal(fields.length(), 4)
    assert.equal(fields[0].name, "name")
    assert.is_true(fields[0].type == reflect.Type.of<string>())
    own alias0 = fields[0].tag<sap.Alias>();
    own desc0 = fields[0].tag<sap.Description>();
    assert.equal(if (alias0 != null) { alias0.name } else { null }, "full_name")
    assert.equal(if (desc0 != null) { desc0.text } else { null }, "person name")
    assert.equal(fields[0].docstring(), "Full legal name.")
    assert.is_true(!fields[0].has_tag<sap.Skip>())
    assert.is_true(fields[3].has_tag<sap.Skip>())
    assert.equal(cls.docstring(), "A person record.")
}

test "generic class fields are substituted" {
    own cls = reflect.Type.of<Box<int>>().as_class() ?? throw "class";
    assert.is_true(cls.fields()[0].type == reflect.Type.of<int>())
}

test "instantiate fills omitted nullable fields with null" {
    own typed_tags: string[] = ["a", "b"];
    own p = reflect.Class.instantiate<Person>({ "name": "Grace", "tags": typed_tags, "secret": 7 });
    assert.equal(p.name, "Grace")
    assert.equal(p.note, null)
    assert.equal(p.tags.length(), 2)
    assert.equal(p.secret, 7)
    own b = reflect.Class.instantiate<Box<int>>({ "value": 99 });
    assert.equal(b.value, 99)
}

function person_from(own fields: map<string, unknown>) -> bool throws never {
    {
        own _ = reflect.Class.instantiate<Person>(own fields);
        false
    } catch (e) {
        reflect.errors.InvalidArgument => true,
    }
}

// An empty list literal is `unknown[]`, which containers' invariance keeps
// out of a `string[]` field.
test "instantiate rejects an invariant container and a missing field" {
    own typed_tags: string[] = ["a", "b"];
    assert.is_true(person_from({ "name": "Grace", "tags": [], "secret": 7 }))
    assert.is_true(person_from({ "name": "Grace", "tags": typed_tags }))
}

test "instantiate rejects an extra field, a non-class and a kind view class" {
    own extra = {
        own _ = reflect.Class.instantiate<Box<int>>({ "value": 1, "extra": 2 });
        false
    } catch (e) {
        reflect.errors.InvalidArgument => true,
    };
    assert.is_true(extra)
    own non_class = {
        own _ = reflect.Class.instantiate<int>({});
        false
    } catch (e) {
        reflect.errors.InvalidArgument => true,
    };
    assert.is_true(non_class)
    own kind_view = {
        own _ = reflect.Class.instantiate<reflect.Class>({ "_ty": reflect.Type.of<Person>() });
        false
    } catch (e) {
        reflect.errors.InvalidArgument => true,
    };
    assert.is_true(kind_view)
}

test "get_field reads a typed field and rejects the wrong type" {
    own typed_tags: string[] = ["a", "b"];
    own sample = Person { name: "Linus", note: null, tags: typed_tags, secret: 42 };
    own got = reflect.Class.get_field<string>(sample, "name") catch (e) {
        reflect.errors.CompilationError => "error",
    };
    assert.equal(got, "Linus")
    own bad_type = {
        own _ = reflect.Class.get_field<int>(sample, "name");
        false
    } catch (e) {
        reflect.errors.CompilationError => true,
    };
    assert.is_true(bad_type)
}

test "AnyClass narrows class instances and reads their fields" {
    own opaque_int: unknown = 42;
    assert.is_true(!(opaque_int is reflect.AnyClass))
    own typed_tags: string[] = ["a", "b"];
    own opaque_person: unknown = Person { name: "Linus", note: null, tags: typed_tags, secret: 42 };
    own ac: reflect.AnyClass = opaque_person else { throw "not a class"; };
    assert.equal(ac.get<string>("name") catch (e) { _ => "" }, "Linus")
    own missing = {
        own _ = ac.get<string>("nope");
        false
    } catch (e) {
        reflect.errors.NotFound => true,
        _ => false,
    };
    assert.is_true(missing)
    own mismatch = {
        own _ = ac.get<int>("name");
        false
    } catch (e) {
        reflect.errors.TypeMismatch => true,
        _ => false,
    };
    assert.is_true(mismatch)
    own found = ac.find<string>("nope") catch (e) {
        reflect.errors.TypeMismatch => "err",
    };
    assert.equal(found, null)
    assert.is_true(ac.has_field("secret"))
    assert.is_true(!ac.has_field("nope"))
}

test "enum values carry schema metadata" {
    own en = reflect.Type.of<Color>().as_enum() ?? throw "enum";
    own vals = en.values();
    assert.equal(en.docstring(), "Primary color enum.")
    assert.equal(vals.length(), 3)
    assert.equal(vals[0].name, "Red")
    own alias0 = vals[0].tag<sap.Alias>();
    own desc0 = vals[0].tag<sap.Description>();
    assert.equal(if (alias0 != null) { alias0.name } else { null }, "r")
    assert.equal(if (desc0 != null) { desc0.text } else { null }, "red color")
    assert.equal(vals[0].docstring(), "Crimson shade.")
    assert.is_true(vals[1].has_tag<sap.Skip>())
}

test "get_value names an enum value and rejects a non-enum" {
    own name = reflect.Enum.get_value(Color.Blue) catch (e) {
        reflect.errors.InvalidArgument => "error",
    };
    assert.equal(name, "Blue")
    own non_enum = {
        own _ = reflect.Enum.get_value("Blue");
        false
    } catch (e) {
        reflect.errors.InvalidArgument => true,
    };
    assert.is_true(non_enum)
}

// `@sap.Skip` does not hide a variant from `value_of`; an alias is not a name.
test "value_of accepts declared names only" {
    own ok = {
        reflect.Enum.value_of<Color>("Red") == Color.Red
            && reflect.Enum.value_of<Color>("Green") == Color.Green
    } catch (e) {
        reflect.errors.InvalidArgument => false,
    };
    assert.is_true(ok)
    own alias = {
        own _ = reflect.Enum.value_of<Color>("r");
        false
    } catch (e) {
        reflect.errors.InvalidArgument => true,
    };
    assert.is_true(alias)
}

test "Union.new builds a union and rejects an empty one" {
    own built = {
        reflect.Union.new([reflect.Type.of<int>(), reflect.Type.of<string>()]).as_type() == reflect.Type.of<int | string>()
    } catch (e) {
        reflect.errors.CompilationError => false,
    };
    assert.is_true(built)
    own empty = {
        own _ = reflect.Union.new([]);
        false
    } catch (e) {
        reflect.errors.CompilationError => true,
    };
    assert.is_true(empty)
}

test "Literal.new and literal views hold their value" {
    assert.equal(reflect.Literal.new("hi").value(), "hi")
    assert.equal(reflect.Literal.new(7).value(), 7)
    assert.equal(reflect.Literal.new(true).value(), true)
    assert.is_true(reflect.Type.of<Color.Red>().as_literal() == null)
    own red = reflect.Type.of<Color.Red>().as_enum_variant() ?? throw "enum variant";
    assert.is_true(red.variant_value() == Color.Red)
    assert.equal(red.name(), "Red")
    assert.equal(red.enum_type().as_type(), reflect.Type.of<Color>())
}

test "Map.new and Tuple.new build their types" {
    assert.is_true(reflect.Map.new(reflect.Type.of<string>(), reflect.Type.of<int>()).as_type() == reflect.Type.of<map<string, int>>())
    assert.is_true(reflect.Tuple.new([reflect.Type.of<int>(), reflect.Type.of<string>()]).as_type() == reflect.Type.of<(int, string)>())
}

test "a function value's view reports optional parameters" {
    own f = reflect.Type.of_value(greet).as_function() ?? throw "function";
    assert.equal(f.params().length(), 2)
    assert.is_true(f.params()[1].optional)
    assert.is_true(f.return_type() == reflect.Type.of<string>())
}

test "Tuple.instantiate builds a tuple that get_element reads" {
    own t = reflect.Tuple.instantiate<(int, string)>([10, "ten"]);
    assert.equal(t.0, 10)
    assert.equal(t.1, "ten")
    assert.equal(reflect.Tuple.get_element(t, 0), 10)
    assert.equal(reflect.Tuple.get_element(t, 1), "ten")
}
