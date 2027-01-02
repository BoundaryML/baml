// Executable oracles for the nine sealed reflection-kind views.

class Foo {
    value: int,

    implements Marker {
        function mark(self) -> string throws never {
            "foo"
        }
    }
}

enum KindColor {
    Red,
    Blue,
}

interface Marker {
    function mark(self) -> string throws never;
}

/// Person docs
@sap.Alias(name = "PersonAlias")
@sap.Description(text = "Person description")
class Person {
    /// Name docs
    @sap.Alias(name = "full_name")
    @sap.Description(text = "Name description")
    name: string,
}

/// Color docs
@sap.Alias(name = "ColorAlias")
@sap.Description(text = "Color description")
enum Color {
    /// Red docs
    @sap.Alias(name = "rouge")
    @sap.Description(text = "Red description")
    Red,
    Blue,
}

type Callback = (x: int, label: string) -> bool throws string;

function classify(t: reflect.Type) -> string {
    match (t.kind()) {
        reflect.Class => "class",
        reflect.GenericClass => "generic_class",
        reflect.Enum => "enum",
        reflect.EnumVariant => "enum_variant",
        reflect.Union => "union",
        reflect.Literal => "literal",
        reflect.Array => "array",
        reflect.Map => "map",
        reflect.Interface => "interface",
        reflect.GenericInterface => "generic_interface",
        reflect.Primitive => "primitive",
        reflect.Function => "function",
        reflect.Tuple => "tuple",
        reflect.TypeAlias => "type_alias",
    }
}

function walk(t: reflect.Type) -> int {
    match (t.kind()) {
        borrow class_view: reflect.Class => 1,
        borrow generic_class_view: reflect.GenericClass => 1,
        borrow enum_view: reflect.Enum => 1,
        borrow enum_variant_view: reflect.EnumVariant => 1,
        borrow union_view: reflect.Union => {
            own count = 1;
            for (borrow member in union_view.member_types()) {
                count += walk(member);
            }
            count
        },
        borrow literal_view: reflect.Literal => 1,
        borrow array_view: reflect.Array => 1 + walk(array_view.element_type()),
        borrow map_view: reflect.Map => 1,
        borrow interface_view: reflect.Interface => 1,
        borrow generic_interface_view: reflect.GenericInterface => 1,
        borrow primitive_view: reflect.Primitive => 1,
        borrow function_view: reflect.Function => 1,
        borrow tuple_view: reflect.Tuple => {
            own count = 1;
            for (borrow element in tuple_view.element_types()) {
                count += walk(element);
            }
            count
        },
        borrow alias_view: reflect.TypeAlias => 1,
    }
}

function read_views(
    union_view: reflect.Union,
    array_view: reflect.Array,
    map_view: reflect.Map,
    interface_view: reflect.Interface,
    function_view: reflect.Function,
) -> bool throws reflect.errors.CompilationError {
    own params = function_view.params();
    own function_schema = match (own reflect.Function.type().kind()) {
        own class_view: reflect.Class => class_view,
        _ => {
            return false;
        },
    };
    union_view.member_types().length() == 2
        && array_view.element_type() == Foo.type()
        && map_view.key_type() == string.type()
        && map_view.value_type() == Foo.type()
        && interface_view.implemented_by(Foo.type())
        && params.length() == 2
        && params[0].name == "x"
        && params[0].type == int.type()
        && params[0].optional == false
        && params[1].name == "label"
        && params[1].type == string.type()
        && function_view.return_type() == bool.type()
        && function_schema.fields().length() == 1
        && function_schema.fields()[0].name == "_ty"
}

function intrinsic_checks() -> bool throws never {
    reflect.Type.of_value(1) == int.type()
        && reflect.Type.of_value(1).as_primitive() != null
        && Foo.type().to_string() == "type_kinds.Foo"
        && int.type().to_string() == "int"
        && KindColor.type().to_string() != ""
        && reflect.Type.of<int | string>().to_string() != ""
        && reflect.Type.of<"fixed">().to_string() != ""
        && reflect.Type.of<Foo[]>().to_string() != ""
        && reflect.Type.of<map<string, Foo>>().to_string() != ""
        && reflect.Type.of<Marker>().to_string() != ""
        && reflect.Type.of<Callback>().to_string() != ""
}

function casts_are_never_throwing(t: reflect.Type) -> bool throws never {
    t.as_class() != null
        && t.as_enum() == null
        && t.as_union() == null
        && t.as_literal() == null
        && t.as_array() == null
        && t.as_map() == null
        && t.as_interface() == null
        && t.as_primitive() == null
        && t.as_function() == null
}

function all_positive_kind_casts_work() -> bool throws never {
    Foo.type().as_class() != null
        && KindColor.type().as_enum() != null
        && reflect.Type.of<int | string>().as_union() != null
        && reflect.Type.of<"fixed">().as_literal() != null
        && reflect.Type.of<Foo[]>().as_array() != null
        && reflect.Type.of<map<string, Foo>>().as_map() != null
        && reflect.Type.of<Marker>().as_interface() != null
        && int.type().as_primitive() != null
        && reflect.Type.of<Callback>().as_function() != null
}

function kind_identity(t: reflect.Type) -> bool throws never {
    t.kind().as_type() == t
}

function every_kind_preserves_identity() -> bool throws never {
    kind_identity(Foo.type())
        && kind_identity(KindColor.type())
        && kind_identity(reflect.Type.of<int | string>())
        && kind_identity(reflect.Type.of<"fixed">())
        && kind_identity(reflect.Type.of<Foo[]>())
        && kind_identity(reflect.Type.of<map<string, Foo>>())
        && kind_identity(reflect.Type.of<Marker>())
        && kind_identity(int.type())
        && kind_identity(reflect.Type.of<Callback>())
}

test "kind_union_is_exhaustive_and_classifies_all_nine_kinds" {
    assert.equal(classify(Foo.type()), "class");
    assert.equal(classify(KindColor.type()), "enum");
    assert.equal(classify(reflect.Type.of<int | string>()), "union");
    assert.equal(classify(reflect.Type.of<"fixed">()), "literal");
    assert.equal(classify(reflect.Type.of<int[]>()), "array");
    assert.equal(classify(reflect.Type.of<map<string, int>>()), "map");
    assert.equal(classify(reflect.Type.of<Marker>()), "interface");
    assert.equal(classify(int.type()), "primitive");
    assert.equal(classify(reflect.Type.of<Callback>()), "function")
}

test "kind_casts_are_nullable_identity_preserving_views" {
    own t = Foo.type();
    own view = t.as_class() ?? throw "expected class kind";
    own optional_count = t.as_class()?.fields()?.length();

    assert.equal(t.kind().as_type(), t);
    assert.equal(view.as_type(), t);
    assert.equal(view, t.as_class() ?? throw "expected the same class kind");
    assert.equal(optional_count, 1);
    assert.is_true(t.as_enum() == null);
    assert.is_true(int.type().as_class() == null);
    assert.equal(int.type().as_primitive()?.as_type(), int.type());
    assert.is_true(Foo.type() is reflect.Type)
}

type EscapedLiteral = "a\"b\\c\n";

function literal_value(t: reflect.Literal) -> unknown throws never {
    t.value()
}

test "literal_values_preserve_primitive_values_and_types" {
    own text = reflect.Type.of<EscapedLiteral>().as_literal() ?? throw "literal";
    own integer = reflect.Type.of<-42>().as_literal() ?? throw "literal";
    own large = reflect.Type.of<90071992547409931234567890n>().as_literal() ?? throw "literal";
    own negative = reflect.Type.of<-90071992547409931234567890n>().as_literal() ?? throw "literal";
    own yes = reflect.Type.of<true>().as_literal() ?? throw "literal";
    own no = reflect.Type.of<false>().as_literal() ?? throw "literal";

    assert.equal(literal_value(text), "a\"b\\c\n");
    assert.equal(literal_value(integer), -42);
    assert.equal(literal_value(large), 90071992547409931234567890n);
    assert.equal(literal_value(negative), -90071992547409931234567890n);
    assert.equal(literal_value(yes), true);
    assert.equal(literal_value(no), false);
    assert.equal(reflect.Type.of_value(large.value()), bigint.type());
    assert.equal(reflect.Type.of_value(integer.value()), int.type());
    assert.is_true(reflect.Type.of<null>().as_literal() == null)
}

test "literal_values_preserve_enum_identity_not_alias_or_name_strings" {
    assert.is_true(reflect.Type.of<Color.Red>().as_literal() == null);
    own red = reflect.Type.of<Color.Red>().as_enum_variant() ?? throw "enum variant";
    own hidden = reflect.Type.of<WithSkippedVariant.Hidden>().as_enum_variant()
        ?? throw "enum variant";
    assert.equal(red.variant_value(), Color.Red);
    assert.equal(reflect.Type.of_value(red.variant_value()), Color.type());
    assert.equal(red.name(), "Red");
    assert.equal(red.enum_type().as_type(), Color.type());
    assert.equal(red.value().docstring(), "Red docs");
    assert.equal(reflect.Enum.get_value(red.variant_value()), "Red");
    assert.equal(hidden.variant_value(), WithSkippedVariant.Hidden)
}

test "enum_get_value_rejects_a_non_enum_with_reflect_invalid_argument" {
    own message = reflect.Enum.get_value(1) catch (e) {
        reflect.errors.InvalidArgument => e.message,
    };
    assert.equal(message, "reflect.Enum.get_value expects an enum value, got int")
}

test "runtime_literal_constructors_roundtrip_values" {
    assert.equal(reflect.Literal.new("hello").value(), "hello");
    assert.equal(reflect.Literal.new(0).value(), 0);
    assert.equal(reflect.Literal.new(-42).value(), -42);
    assert.equal(reflect.Literal.new(true).value(), true);
    assert.equal(reflect.Literal.new(false).value(), false)
}

test "runtime_package_enum_literal_values_keep_their_declaration" {
    own package = reflect.Package.compile(
        {
            "schema.baml": `enum Choice { FIRST SECOND } function pick() -> Choice.FIRST { Choice.FIRST }`,
        },
    );
    own functions = package.functions();
    borrow fn_view = functions.get("root.pick") ?? throw "missing function";
    own variant_view = fn_view.return_type().as_enum_variant() ?? throw "enum variant";
    own en = package.get_enum("root.Choice");
    own value = variant_view.variant_value();
    assert.equal(variant_view.enum_type().as_type(), en.as_type());
    assert.equal(reflect.Type.of_value(value), en.as_type());
    assert.equal(reflect.Enum.get_value(value), "FIRST")
}

test "class_and_enum_readback_preserves_schema_metadata" {
    own class_view = Person.type().as_class() ?? throw "class";
    own field = class_view.fields()[0];
    own enum_view = Color.type().as_enum() ?? throw "enum";
    own red = enum_view.values()[0];

    own class_alias = class_view.tag<sap.Alias>();
    own class_desc = class_view.tag<sap.Description>();
    assert.equal(if (class_alias != null) { class_alias.name } else { null }, "PersonAlias");
    assert.equal(if (class_desc != null) { class_desc.text } else { null }, "Person description");
    assert.equal(class_view.docstring(), "Person docs");
    assert.equal(field.name, "name");
    assert.equal(field.type, string.type());
    own field_alias = field.tag<sap.Alias>();
    own field_desc = field.tag<sap.Description>();
    assert.equal(if (field_alias != null) { field_alias.name } else { null }, "full_name");
    assert.equal(if (field_desc != null) { field_desc.text } else { null }, "Name description");
    assert.equal(field.docstring(), "Name docs");
    own enum_alias = enum_view.tag<sap.Alias>();
    own enum_desc = enum_view.tag<sap.Description>();
    assert.equal(if (enum_alias != null) { enum_alias.name } else { null }, "ColorAlias");
    assert.equal(if (enum_desc != null) { enum_desc.text } else { null }, "Color description");
    assert.equal(enum_view.docstring(), "Color docs");
    assert.equal(red.name, "Red");
    own red_alias = red.tag<sap.Alias>();
    own red_desc = red.tag<sap.Description>();
    assert.equal(if (red_alias != null) { red_alias.name } else { null }, "rouge");
    assert.equal(if (red_desc != null) { red_desc.text } else { null }, "Red description");
    assert.equal(red.docstring(), "Red docs")
}

class WithSkippedField {
    kept: string,
    @sap.Skip
    hidden: string?,
}

enum WithSkippedVariant {
    Kept,
    @sap.Skip
    Hidden,
}

test "skip_flag_reads_back_on_fields_and_variants_only" {
    own class_view = WithSkippedField.type().as_class() ?? throw "class";
    own enum_view = WithSkippedVariant.type().as_enum() ?? throw "enum";

    assert.equal(class_view.fields()[0].has_tag<sap.Skip>(), false);
    assert.is_true(class_view.fields()[1].has_tag<sap.Skip>());
    assert.equal(enum_view.values()[0].has_tag<sap.Skip>(), false);
    assert.is_true(enum_view.values()[1].has_tag<sap.Skip>());
    // Rows built without the flag default to not skipped.
    assert.equal(reflect.Enum.value("Fresh").has_tag<sap.Skip>(), false)
}

test "enum_rebuilt_from_reflected_rows_keeps_skip" {
    own enum_view = WithSkippedVariant.type().as_enum() ?? throw "enum";
    own rows: (string | reflect.enum.Value)[] = [];
    for (own row in enum_view.values()) {
        rows.push(own row);
    }
    own rebuilt = reflect.Enum.new("Rebuilt", rows).as_type().as_enum() ?? throw "rebuilt";
    assert.equal(rebuilt.values()[0].has_tag<sap.Skip>(), false);
    assert.is_true(rebuilt.values()[1].has_tag<sap.Skip>())
}

test "nested_type_walker_and_kind_specific_readback_work_end_to_end" {
    own union_view = reflect.Type.of<int | string>().as_union() ?? throw "union";
    own array_view = reflect.Type.of<Foo[]>().as_array() ?? throw "array";
    own map_view = reflect.Type.of<map<string, Foo>>().as_map() ?? throw "map";
    own interface_view = reflect.Type.of<Marker>().as_interface() ?? throw "interface";
    own function_view = reflect.Type.of<Callback>().as_function() ?? throw "function";

    assert.equal(walk(reflect.Type.of<(Foo | string[])[]>()), 5);
    assert.is_true(read_views(union_view, array_view, map_view, interface_view, function_view));
    assert.is_true(intrinsic_checks());
    assert.is_true(casts_are_never_throwing(Foo.type()));
    assert.is_true(all_positive_kind_casts_work());
    assert.is_true(every_kind_preserves_identity())
}

test "nested_views_of_a_runtime_type_keep_its_definitions" {
    own choice = reflect.Enum.new("Choice", ["FIRST", "SECOND"]).as_type();

    own root_type = reflect.Class.new("Root", { "choices": choice.array() }).as_type();
    own root_class = root_type.as_class() ?? throw "expected class";
    own root_fields = root_class.fields();
    borrow field = root_fields.at(0) ?? throw "expected field";
    borrow field_type = field.type;
    own array = field_type.as_array() ?? throw "expected array";
    own from_array = array.element_type().as_enum() ?? throw "expected array enum";

    own map_view = reflect.Map.new(string.type(), choice).as_type().as_map() ?? throw "expected map";
    own from_map_value = map_view.value_type().as_enum() ?? throw "expected map enum";

    own union_view = reflect.Union.new([choice, int.type()]).as_type().as_union()
        ?? throw "expected union";
    own union_members = union_view.member_types();
    borrow member = union_members.at(0) ?? throw "expected member";
    own from_union = member.as_enum() ?? throw "expected union enum";

    assert.equal((from_array.values().at(0) ?? throw "array rows").name, "FIRST");
    assert.equal((from_map_value.values().at(1) ?? throw "map rows").name, "SECOND");
    assert.equal((from_union.values().at(0) ?? throw "union rows").name, "FIRST")
}

test "map_key_type_view_keeps_runtime_definitions" {
    own choice = reflect.Enum.new("Choice", ["FIRST", "SECOND"]).as_type();
    own map_view = reflect.Map.new(choice, int.type()).as_type().as_map() ?? throw "expected map";
    own key_enum = map_view.key_type().as_enum() ?? throw "expected key enum";
    assert.equal((key_enum.values().at(1) ?? throw "key rows").name, "SECOND")
}

test "literal_views_return_values_for_all_public_literal_kinds" {
    own string_view = reflect.Literal.new("line\nquoted \"text\"");
    own int_view = reflect.Type.of<-42>().as_literal() ?? throw "int literal";
    own bigint_view = reflect.Type.of<123456789012345678901234567890n>().as_literal() ?? throw "bigint literal";
    own bool_view = reflect.Type.of<true>().as_literal() ?? throw "bool literal";

    assert.equal(string_view.value(), "line\nquoted \"text\"");
    assert.equal((reflect.Type.of<"fixed">().as_literal() ?? throw "static string literal").value(), "fixed");
    assert.equal(int_view.value(), -42);
    assert.equal(bigint_view.value(), 123456789012345678901234567890n);
    assert.equal(bool_view.value(), true);
    assert.equal(reflect.Literal.new(123456789012345678901234567890n).value(), bigint_view.value())
}

test "nested_class_of_a_runtime_package_type_reads_back" {
    own package = reflect.Package.compile(
        { "schema.baml": `class Leaf { name: string } class Root { leaf: Leaf }` },
    );
    own root_decl = package.get_class("root.Root").as_type().as_class()
        ?? throw "expected a class view";
    own root_fields = root_decl.fields();
    borrow field = root_fields.at(0) ?? throw "missing field";
    borrow field_type = field.type;
    own leaf = field_type.as_class() ?? throw "expected a class view";
    own leaf_fields = leaf.fields();
    borrow leaf_field = leaf_fields.at(0) ?? throw "expected a leaf field";
    assert.equal(leaf_field.name, "name")
}

test "function_views_of_a_runtime_package_keep_its_definitions" {
    own package = reflect.Package.compile({
        "schema.baml": `enum Choice { FIRST SECOND } class PickErr { detail: string } function pick(c: Choice) -> Choice throws PickErr { c }`,
    });

    own functions = package.functions();
    borrow view = functions.get("root.pick") ?? throw "missing pick";
    own returned = view.return_type().as_enum() ?? throw "expected a return enum";
    own returned_values = returned.values();
    borrow returned_row = returned_values.at(0) ?? throw "no return rows";
    own thrown = view.throws_type().as_class() ?? throw "expected a throws class";
    own thrown_fields = thrown.fields();
    borrow thrown_field = thrown_fields.at(0) ?? throw "no throws fields";
    own view_params = view.params();
    borrow param = view_params.at(0) ?? throw "expected a param";
    own param_enum = param.type.as_enum() ?? throw "expected a param enum";
    own param_values = param_enum.values();
    borrow param_row = param_values.at(1) ?? throw "no param rows";

    own callable = package.get_function<reflect.AnyFunction<Returns = unknown, Throws = unknown>>("root.pick");
    own sig = reflect.signature(callable);
    own sig_returns = sig.returns.as_enum() ?? throw "expected a signature return enum";
    own sig_return_values = sig_returns.values();
    borrow sig_return_row = sig_return_values.at(0) ?? throw "no signature return rows";
    own sig_errors = sig.errors.as_class() ?? throw "expected a signature error class";
    own sig_error_fields = sig_errors.fields();
    borrow sig_error_field = sig_error_fields.at(0) ?? throw "no signature error fields";
    borrow arg = sig.args.at(0) ?? throw "expected a signature arg";
    own sig_arg = arg.type.as_enum() ?? throw "expected a signature arg enum";
    own sig_arg_values = sig_arg.values();
    borrow sig_arg_row = sig_arg_values.at(1) ?? throw "no signature arg rows";

    assert.equal(returned_row.name, "FIRST");
    assert.equal(thrown_field.name, "detail");
    assert.equal(param_row.name, "SECOND");
    assert.equal(sig_return_row.name, "FIRST");
    assert.equal(sig_error_field.name, "detail");
    assert.equal(sig_arg_row.name, "SECOND")
}

class NotFoundErr {
    id: string,
}

class ConflictErr {
    reason: string,
}

type PureCallback = (x: int) -> int throws never;

type UnionThrowsCallback = (x: int) -> bool throws NotFoundErr | ConflictErr;

type UnknownThrowsCallback = () -> void throws unknown;

function throw_union_handler(x: int) -> bool throws NotFoundErr | ConflictErr {
    if (x == 0) {
        throw NotFoundErr { id: "missing" };
    }
    if (x < 0) {
        throw ConflictErr { reason: "negative" };
    }
    true
}

function pure_handler(x: int) -> int throws never {
    x + 1
}

function generic_error_handler<E>(x: int, own err: E) -> int throws E {
    if (x < 0) {
        throw err;
    }
    x
}

class ThrowsService {
    prefix: string,

    function run(self, x: int) -> string throws NotFoundErr | ConflictErr {
        if (x == 0) {
            throw NotFoundErr { id: self.prefix };
        }
        if (x < 0) {
            throw ConflictErr {
                reason: self.prefix,
            };
        }
        self.prefix
    }
}

test "function_throws_type_reflects_error_signatures" {
    own cb_view = reflect.Type.of<Callback>().as_function() ?? throw "callback";
    assert.equal(cb_view.throws_type(), string.type());

    own pure_view = reflect.Type.of<PureCallback>().as_function() ?? throw "pure";
    assert.equal(pure_view.throws_type(), reflect.Type.of<never>());

    own unknown_view = reflect.Type.of<UnknownThrowsCallback>().as_function() ?? throw "unknown";
    assert.equal(unknown_view.throws_type(), reflect.Type.of<unknown>());

    own union_fn = reflect.Type.of<UnionThrowsCallback>().as_function() ?? throw "union fn";
    assert.equal(
        union_fn.throws_type(),
        reflect.Type.of<NotFoundErr | ConflictErr>(),
    );
    own union_err = union_fn.throws_type().as_union() ?? throw "throws union";
    assert.equal(union_err.member_types().length(), 2);

    own handler_view = reflect.Type.of_value(throw_union_handler).as_function() ?? throw "handler";
    assert.equal(
        handler_view.throws_type(),
        reflect.Type.of<NotFoundErr | ConflictErr>(),
    );

    own pure_val_view = reflect.Type.of_value(pure_handler).as_function() ?? throw "pure val";
    assert.equal(pure_val_view.throws_type(), reflect.Type.of<never>());

    own spec_fn: (x: int, own err: ConflictErr) -> int throws ConflictErr =
        generic_error_handler<ConflictErr>;
    own spec_view = reflect.Type.of_value(spec_fn).as_function() ?? throw "generic spec";
    assert.equal(spec_view.throws_type(), ConflictErr.type());

    own lam = (x: int) -> int throws NotFoundErr {
        if (x < 0) {
            throw NotFoundErr { id: "neg" };
        }
        x
    };
    own lam_view = reflect.Type.of_value(lam).as_function() ?? throw "lambda";
    assert.equal(lam_view.throws_type(), NotFoundErr.type());

    own svc = ThrowsService { prefix: "ok" };
    own bound_view = reflect.Type.of_value(svc.run).as_function() ?? throw "bound method";
    assert.equal(
        bound_view.throws_type(),
        reflect.Type.of<NotFoundErr | ConflictErr>(),
    );

    own current_fns = reflect.Package.current().functions();
    borrow pkg_fn = current_fns
        .get("root.type_kinds.throw_union_handler")
        ?? throw "pkg fn";
    assert.equal(
        pkg_fn.throws_type(),
        reflect.Type.of<NotFoundErr | ConflictErr>(),
    );
    borrow pkg_pure = current_fns
        .get("root.type_kinds.pure_handler")
        ?? throw "pkg pure";
    assert.equal(pkg_pure.throws_type(), reflect.Type.of<never>())
}
