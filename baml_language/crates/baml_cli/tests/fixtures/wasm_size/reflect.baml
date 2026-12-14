// The program of `e2e_reflect_kinds_views_instantiate_and_anyclass` in
// crates/baml_tests/tests/cranelift_e2e.rs (entry point `main_test`).
/// Primary color enum.
enum Color {
    /// Crimson shade.
    Red @alias("r") @description("red color"),
    Green @skip,
    Blue,
}

/// A person record.
class Person {
    /// Full legal name.
    name: string @alias("full_name") @description("person name"),
    note: string?,
    tags: string[],
    secret: int @skip,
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

function main_test() -> string throws never {
    // 1. All 10 kind views + `as_*` + `as_type()` roundtrips.
    let k_cls = match (reflect.Type.of<Person>().as_class()) {
        let v: reflect.Class => v.as_type() == reflect.Type.of<Person>() && v.name() == "Person",
        null => false,
    };
    let k_en = match (reflect.Type.of<Color>().as_enum()) {
        let v: reflect.Enum => v.as_type() == reflect.Type.of<Color>() && v.name() == "Color",
        null => false,
    };
    let k_uni = match (reflect.Type.of<int | string>().as_union()) {
        let v: reflect.Union => v.as_type() == reflect.Type.of<int | string>() && v.member_types().length() == 2,
        null => false,
    };
    let k_lit = match (reflect.Type.of<"ok">().as_literal()) {
        let v: reflect.Literal => v.as_type() == reflect.Type.of<"ok">() && v.value() == "ok",
        null => false,
    };
    let k_arr = match (reflect.Type.of<int[]>().as_array()) {
        let v: reflect.Array => v.element_type() == reflect.Type.of<int>(),
        null => false,
    };
    let k_map = match (reflect.Type.of<map<string, int>>().as_map()) {
        let v: reflect.Map => v.key_type() == reflect.Type.of<string>() && v.value_type() == reflect.Type.of<int>(),
        null => false,
    };
    let k_if = match (reflect.Type.of<Named>().as_interface()) {
        let v: reflect.Interface => v.as_type() == reflect.Type.of<Named>(),
        null => false,
    };
    let k_prim = match (reflect.Type.of<int>().as_primitive()) {
        let v: reflect.Primitive => v.as_type() == reflect.Type.of<int>(),
        null => false,
    };
    let k_fn = match (reflect.Type.of<IntToStr>().as_function()) {
        let v: reflect.Function => v.params().length() == 1 && v.params()[0].type == reflect.Type.of<int>() && v.return_type() == reflect.Type.of<string>(),
        null => false,
    };
    let k_tup = match (reflect.Type.of<(int, bool)>().as_tuple()) {
        let v: reflect.Tuple => v.element_types().length() == 2 && v.element_types()[0] == reflect.Type.of<int>() && v.element_types()[1] == reflect.Type.of<bool>(),
        null => false,
    };

    // 2. Class fields (generic substitution + metadata) & class metadata.
    let p_cls = match (reflect.Type.of<Person>().as_class()) {
        let c: reflect.Class => c,
        null => { return "fail:person_class"; },
    };
    let p_fields = p_cls.fields();
    let f0_ok = p_fields.length() == 4
        && p_fields[0].name == "name"
        && p_fields[0].type == reflect.Type.of<string>()
        && p_fields[0].meta.alias == "full_name"
        && p_fields[0].meta.description == "person name"
        && p_fields[0].meta.docstring == "Full legal name."
        && !p_fields[0].meta.skip
        && p_fields[3].meta.skip;
    let p_meta_ok = p_cls.metadata().docstring == "A person record.";
    let box_field_ok = match (reflect.Type.of<Box<int>>().as_class()) {
        let c: reflect.Class => c.fields()[0].type == reflect.Type.of<int>(),
        null => false,
    };

    // 3. `Class.instantiate<T>` (ordinary, nullable omission, generic, error paths).
    let typed_tags: string[] = ["a", "b"];
    let inst_ok = {
        let p = reflect.Class.instantiate<Person>({
            "name": "Grace",
            "tags": typed_tags,
            "secret": 7,
        });
        p.name == "Grace" && p.note == null && p.tags.length() == 2 && p.secret == 7
    } catch (e) {
        reflect.errors.InvalidArgument => false,
    };
    let inst_generic_ok = {
        let b = reflect.Class.instantiate<Box<int>>({ "value": 99 });
        b.value == 99
    } catch (e) {
        reflect.errors.InvalidArgument => false,
    };
    // Container invariance: `unknown[]` (`[]`) rejected for `string[]` field.
    let inst_inv_err = {
        let _ = reflect.Class.instantiate<Person>({
            "name": "Grace",
            "tags": [],
            "secret": 7,
        });
        false
    } catch (e) {
        reflect.errors.InvalidArgument => true,
    };
    // Missing required field rejected.
    let inst_missing_err = {
        let _ = reflect.Class.instantiate<Person>({ "name": "Grace", "tags": typed_tags });
        false
    } catch (e) {
        reflect.errors.InvalidArgument => true,
    };
    // Extra unknown field rejected.
    let inst_extra_err = {
        let _ = reflect.Class.instantiate<Box<int>>({ "value": 1, "extra": 2 });
        false
    } catch (e) {
        reflect.errors.InvalidArgument => true,
    };
    // Non-class & reflection-kind targets rejected.
    let inst_non_cls_err = {
        let _ = reflect.Class.instantiate<int>({});
        false
    } catch (e) {
        reflect.errors.InvalidArgument => true,
    };
    let inst_kind_err = {
        let _ = reflect.Class.instantiate<reflect.Class>({ "_ty": reflect.Type.of<Person>() });
        false
    } catch (e) {
        reflect.errors.InvalidArgument => true,
    };

    // 4. `Class.get_field<T>` + `reflect.AnyClass` pure-BAML surface.
    let sample = Person { name: "Linus", note: null, tags: typed_tags, secret: 42 };
    let gf_ok = {
        reflect.Class.get_field<string>(sample, "name") == "Linus"
    } catch (e) {
        reflect.errors.CompilationError => false,
    };
    let gf_bad_ty = {
        let _ = reflect.Class.get_field<int>(sample, "name");
        false
    } catch (e) {
        reflect.errors.CompilationError => true,
    };
    let opaque_int: unknown = 42;
    let not_any_cls = !(opaque_int is reflect.AnyClass);
    let opaque_person: unknown = sample;
    let any_cls_ok = match (opaque_person) {
        let ac: reflect.AnyClass => {
            let got_name = ac.get<string>("name") catch (e) { _ => "" };
            let missing_ok = {
                let _ = ac.get<string>("nope");
                false
            } catch (e) {
                reflect.errors.NotFound => true,
                _ => false,
            };
            let mismatch_ok = {
                let _ = ac.get<int>("name");
                false
            } catch (e) {
                reflect.errors.TypeMismatch => true,
                _ => false,
            };
            let find_missing_ok = (ac.find<string>("nope") catch (e) {
                reflect.errors.TypeMismatch => "err",
            }) == null;
            ac.has_field("secret")
                && !ac.has_field("nope")
                && got_name == "Linus"
                && find_missing_ok
                && missing_ok
                && mismatch_ok
        },
        _ => false,
    };

    // 5. `Enum.values`, `Enum.metadata`, `Enum.get_value`, `Enum.value_of<T>`.
    let en_view = match (reflect.Type.of<Color>().as_enum()) {
        let e: reflect.Enum => e,
        null => { return "fail:color_enum"; },
    };
    let en_vals = en_view.values();
    let en_meta_ok = en_view.metadata().docstring == "Primary color enum."
        && en_vals.length() == 3
        && en_vals[0].name == "Red"
        && en_vals[0].meta.alias == "r"
        && en_vals[0].meta.description == "red color"
        && en_vals[0].meta.docstring == "Crimson shade."
        && en_vals[1].meta.skip;
    let en_get_ok = {
        reflect.Enum.get_value(Color.Blue) == "Blue"
    } catch (e) {
        reflect.errors.InvalidArgument => false,
    };
    let en_get_err = {
        let _ = reflect.Enum.get_value("Blue");
        false
    } catch (e) {
        reflect.errors.InvalidArgument => true,
    };
    let en_valof_ok = {
        reflect.Enum.value_of<Color>("Red") == Color.Red
            && reflect.Enum.value_of<Color>("Green") == Color.Green
    } catch (e) {
        reflect.errors.InvalidArgument => false,
    };
    let en_valof_alias_err = {
        let _ = reflect.Enum.value_of<Color>("r");
        false
    } catch (e) {
        reflect.errors.InvalidArgument => true,
    };

    // 6. `Union.new`, `Literal.new`/`value` (incl. enum variant), `Map.new`, `Tuple.new`/`instantiate`/`get_element`, `Function`.
    let uni_new_ok = {
        let u = reflect.Union.new([reflect.Type.of<int>(), reflect.Type.of<string>()]);
        u.as_type() == reflect.Type.of<int | string>()
    } catch (e) {
        reflect.errors.CompilationError => false,
    };
    let uni_empty_err = {
        let _ = reflect.Union.new([]);
        false
    } catch (e) {
        reflect.errors.CompilationError => true,
    };
    let lit_ok = reflect.Literal.new("hi").value() == "hi"
        && reflect.Literal.new(7).value() == 7
        && reflect.Literal.new(true).value() == true
        && match (reflect.Type.of<Color.Red>().as_literal()) {
            let l: reflect.Literal => l.value() == Color.Red,
            null => false,
        };
    let map_new_ok = reflect.Map.new(reflect.Type.of<string>(), reflect.Type.of<int>()).as_type()
        == reflect.Type.of<map<string, int>>();
    let fn_of_val_ok = match (reflect.Type.of_value(greet).as_function()) {
        let f: reflect.Function => f.params().length() == 2 && f.params()[1].optional && f.return_type() == reflect.Type.of<string>(),
        null => false,
    };
    let tup_new_ok = reflect.Tuple.new([reflect.Type.of<int>(), reflect.Type.of<string>()]).as_type()
        == reflect.Type.of<(int, string)>();
    let tup_inst_ok = {
        let t = reflect.Tuple.instantiate<(int, string)>([10, "ten"]);
        let e0 = reflect.Tuple.get_element(t, 0);
        let e1 = reflect.Tuple.get_element(t, 1);
        t.0 == 10 && t.1 == "ten" && e0 == 10 && e1 == "ten"
    } catch (e) {
        reflect.errors.InvalidArgument => false,
    };
    let tup_oob_err = {
        let _ = reflect.Tuple.get_element((1, "a"), 5);
        false
    } catch (e) {
        reflect.errors.InvalidArgument => true,
    };

    `${k_cls}:${k_en}:${k_uni}:${k_lit}:${k_arr}:${k_map}:${k_if}:${k_prim}:${k_fn}:${k_tup}|${f0_ok}:${p_meta_ok}:${box_field_ok}|${inst_ok}:${inst_generic_ok}:${inst_inv_err}:${inst_missing_err}:${inst_extra_err}:${inst_non_cls_err}:${inst_kind_err}|${gf_ok}:${gf_bad_ty}:${not_any_cls}:${any_cls_ok}|${en_meta_ok}:${en_get_ok}:${en_get_err}:${en_valof_ok}:${en_valof_alias_err}|${uni_new_ok}:${uni_empty_err}:${lit_ok}:${map_new_ok}:${fn_of_val_ok}:${tup_new_ok}:${tup_inst_ok}:${tup_oob_err}`
}
