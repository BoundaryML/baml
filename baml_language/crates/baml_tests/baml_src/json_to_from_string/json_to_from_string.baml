// Tests for baml.json.stringify / from_string<T>.
//
// Converted from crates/baml_tests/tests/json_to_from_string.rs.
//
// Tests that read struct fields through `let` locals are moved into helper
// functions to avoid the test-block local-boxing VM bug (field access on a
// stored local throws `expected Instance, got Any`).
//
// decode_error_path_points_at_missing_field checks the baml.json.DecodeError
// path and message with the std `assert` helpers.

// ─── Simple class round-trip ──────────────────────────────────────────────────

class User { name: string  age: int }

test "to_string_simple_class" {
    assert.equal(
        baml.json.stringify(User { name: "Ada", age: 30 }),
        "{\"name\":\"Ada\",\"age\":30}",
    )
}

function from_string_simple_class_name() -> string {
    own u: User = baml.json.decode<User>("{\"name\":\"Ada\",\"age\":30}");
    u.name
}

test "from_string_simple_class" {
    assert.equal(from_string_simple_class_name(), "Ada")
}

function from_string_infers_simple_class_name() -> string {
    own u: User = baml.json.decode("{\"name\":\"Ada\",\"age\":30}");
    u.name
}

test "from_string_infers_simple_class" {
    assert.equal(from_string_infers_simple_class_name(), "Ada")
}

function to_string_infers_simple_class() -> string {
    baml.json.stringify(User { name: "Ada", age: 30 })
}

test "to_string_infers_simple_class" {
    assert.equal(to_string_infers_simple_class(), "{\"name\":\"Ada\",\"age\":30}")
}

function roundtrip_simple_age() -> int {
    own u: User = User { name: "Ada", age: 30 };
    own s: string = baml.json.stringify(u);
    own v: User = baml.json.decode<User>(s);
    v.age
}

test "roundtrip_simple" {
    assert.equal(roundtrip_simple_age(), 30)
}

class BigintRecord { id: bigint  exact: 42n }

function bigint_record_json_roundtrip_is_exact() -> bool {
    own expected = 123456789012345678901234567890n;
    own record = baml.json.decode<BigintRecord>(
        "{\"id\":123456789012345678901234567890,\"exact\":42}",
    );
    record.id == expected && record.exact == 42n
}

function bigint_record_numeric_strings_decode_exactly() -> bool {
    own expected = 123456789012345678901234567890n;
    own record = baml.json.decode<BigintRecord>(
        "{\"id\":\"123456789012345678901234567890\",\"exact\":\"42\"}",
    );
    record.id == expected && record.exact == 42n
}

test "bigint_and_literal_bigint_json_roundtrip" {
    own large = 123456789012345678901234567890n;
    own encoded = baml.json.stringify(large);
    assert.equal(encoded, "123456789012345678901234567890");
    assert.equal(baml.json.decode<bigint>(encoded), large);
    assert.equal(baml.json.decode<42n>("42"), 42n);
    assert.is_true(bigint_record_json_roundtrip_is_exact());
    assert.is_true(bigint_record_numeric_strings_decode_exactly())
}

test "literal_bigint_json_rejects_wrong_value" {
    {
        own wrong: 42n = baml.json.decode<42n>("43");
        baml.sys.panic("expected literal bigint mismatch")
    } catch (e) {
        baml.json.DecodeError => null
    };
    {
        own wrong: 42n = baml.json.decode<42n>("\"43\"");
        baml.sys.panic("expected numeric-string literal bigint mismatch")
    } catch (e) {
        baml.json.DecodeError => null
    }
}

test "bigint_json_accepts_numeric_strings" {
    assert.equal(baml.json.decode<bigint>("\"42\""), 42n);
    assert.equal(baml.json.decode<bigint>("\"-42\""), -42n);
    assert.equal(baml.json.decode<bigint>("\"+00042\""), 42n);
    assert.equal(baml.json.decode<bigint>("\"-0\""), 0n);
    assert.equal(
        baml.json.decode<bigint>("\"123456789012345678901234567890\""),
        123456789012345678901234567890n,
    );
    assert.equal(baml.json.decode<42n>("\"42\""), 42n)
}

function bigint_numeric_string_collections_decode_exactly() -> bool {
    own items = baml.json.decode<bigint[]>("[\"1\",\"-2\"]");
    own by_name = baml.json.decode<map<string, bigint>>("{\"a\":\"9\"}");
    items.at(0) == 1n && items.at(1) == -2n && by_name.get("a") == 9n
}

test "bigint_numeric_string_collections" {
    assert.is_true(bigint_numeric_string_collections_decode_exactly())
}

function bigint_first_numeric_string_union_selects_bigint() -> bool {
    own value: bigint | string = baml.json.decode<bigint | string>("\"42\"");
    match (value) {
        borrow n: bigint => n == 42n
        _ => false
    }
}

function string_first_numeric_string_union_selects_string() -> bool {
    own value: string | bigint = baml.json.decode<string | bigint>("\"42\"");
    match (value) {
        borrow s: string => s == "42"
        _ => false
    }
}

test "bigint_numeric_string_union_order" {
    assert.is_true(bigint_first_numeric_string_union_selects_bigint());
    assert.is_true(string_first_numeric_string_union_selects_string())
}

test "bigint_json_rejects_fractions_exponents_and_non_numeric_strings" {
    {
        own wrong: bigint = baml.json.decode<bigint>("12.5");
        baml.sys.panic("expected fractional JSON number to fail")
    } catch (e) {
        baml.json.DecodeError => null
    };
    {
        own wrong: bigint = baml.json.decode<bigint>("1e3");
        baml.sys.panic("expected exponential JSON number to fail")
    } catch (e) {
        baml.json.DecodeError => null
    };
    {
        own wrong: bigint = baml.json.decode<bigint>("\"12.5\"");
        baml.sys.panic("expected fractional numeric string to fail")
    } catch (e) {
        baml.json.DecodeError => null
    };
    {
        own wrong: bigint = baml.json.decode<bigint>("\"1e3\"");
        baml.sys.panic("expected exponential numeric string to fail")
    } catch (e) {
        baml.json.DecodeError => null
    };
    {
        own wrong: bigint = baml.json.decode<bigint>("\" 42\"");
        baml.sys.panic("expected whitespace-padded numeric string to fail")
    } catch (e) {
        baml.json.DecodeError => null
    }
}

test "all_bigint_decoders_accept_numeric_strings" {
    own j: json = baml.json.parse("\"+00042\"");
    assert.equal(baml.json.to<bigint>(j), 42n);
    assert.equal(baml.json.to<bigint>(j), 42n);
    assert.equal(baml.json.decode<bigint>("\"+00042\""), 42n);
    assert.equal(baml.json.to<42n>(j), 42n);
    assert.equal(baml.json.to<42n>(j), 42n);
    assert.equal(baml.json.decode<42n>("\"+00042\""), 42n);
    assert.equal(
        baml.json.to<bigint>("-123456789012345678901234567890"),
        -123456789012345678901234567890n,
    );
    assert.equal(baml.json.to<bigint>("-0"), 0n);
    assert.equal(baml.json.stringify(j), "\"+00042\"");
    assert.equal(baml.json.to<string>(j), "+00042")
}

function to_bigint_numeric_string_collections_decode_exactly() -> bool {
    own records = baml.json.to<BigintRecord[]>(
        baml.json.parse("[{\"id\":\"123456789012345678901234567890\",\"exact\":\"42\"}]"),
    );
    borrow record = records.at(0);
    if (record == null) {
        return false;
    }
    own items = baml.json.to<bigint[]>(baml.json.parse("[\"1\",\"-2\"]"));
    own by_name = baml.json.to<map<string, 42n>>(baml.json.parse("{\"a\":\"42\"}"));
    own optional = baml.json.to<bigint?>("42");
    record.id == 123456789012345678901234567890n
        && record.exact == 42n
        && items.at(0) == 1n
        && items.at(1) == -2n
        && by_name.get("a") == 42n
        && optional == 42n
}

test "to_bigint_numeric_string_collections" {
    assert.is_true(to_bigint_numeric_string_collections_decode_exactly());
    assert.equal(baml.json.to<bigint?>(null), null)
}

function to_bigint_first_numeric_string_union_selects_bigint() -> bool {
    own value = baml.json.to<bigint | string>("42");
    match (value) {
        borrow n: bigint => n == 42n,
        _ => false,
    }
}

function to_string_first_numeric_string_union_selects_string() -> bool {
    own value = baml.json.to<string | bigint>("42");
    match (value) {
        borrow s: string => s == "42",
        _ => false,
    }
}

test "to_bigint_numeric_string_union_order" {
    assert.is_true(to_bigint_first_numeric_string_union_selects_bigint());
    assert.is_true(to_string_first_numeric_string_union_selects_string())
}

test "to_bigint_rejects_invalid_strings_and_literal_mismatches" {
    for (borrow text in ["", "12.5", "1e3", " 42", "0x2a", "hello"]) {
        {
            own wrong = baml.json.to<bigint>(text);
            baml.sys.panic("expected invalid bigint string to fail")
        } catch (e) {
            baml.json.DecodeError => null
        }
    }
    ;
    {
        own wrong = baml.json.to<42n>("43");
        baml.sys.panic("expected numeric-string literal bigint mismatch")
    } catch (e) {
        baml.json.DecodeError => null
    }
}

// ─── Composite generic ─────────────────────────────────────────────────────────

class Container<T> { item: T }

function composite_generic_roundtrip_name() -> string {
    own c: Container<User> = Container<User> { item: User { name: "Ada", age: 30 } };
    own s: string = baml.json.stringify(c);
    own d: Container<User> = baml.json.decode<Container<User>>(s);
    d.item.name
}

test "composite_generic_roundtrip" {
    assert.equal(composite_generic_roundtrip_name(), "Ada")
}

// ─── Generic forwarding (mirrors reflect_type_of_generic.rs) ─────────────────

function fetch_as<T>(s: string) -> T throws baml.json.ParseError | baml.json.DecodeError {
    baml.json.decode<T>(s)
}

function generic_forwarding_user_name() -> string {
    own u: User = fetch_as<User>("{\"name\":\"Ada\",\"age\":30}");
    u.name
}

test "generic_forwarding_user" {
    assert.equal(generic_forwarding_user_name(), "Ada")
}

function generic_forwarding_composite_name() -> string {
    own c: Container<User> = fetch_as<Container<User>>("{\"item\":{\"name\":\"Ada\",\"age\":30}}");
    c.item.name
}

test "generic_forwarding_composite" {
    assert.equal(generic_forwarding_composite_name(), "Ada")
}

// ─── Three-level forwarding ───────────────────────────────────────────────────

class UserSimple { name: string }

function level1<T>(s: string) -> T throws baml.json.ParseError | baml.json.DecodeError {
    baml.json.decode<T>(s)
}
function level2<T>(s: string) -> T throws baml.json.ParseError | baml.json.DecodeError {
    level1<T>(s)
}
function level3<T>(s: string) -> T throws baml.json.ParseError | baml.json.DecodeError {
    level2<T>(s)
}

function three_level_name() -> string {
    own u: UserSimple = level3<UserSimple>("{\"name\":\"Ada\"}");
    u.name
}

test "three_level_forwarding" {
    assert.equal(three_level_name(), "Ada")
}

// ─── Closure captures type-arg ────────────────────────────────────────────────

function make_decoder<T>() -> (string) -> T throws baml.json.ParseError | baml.json.DecodeError {
    return (s: string) -> T throws baml.json.ParseError | baml.json.DecodeError { baml.json.decode<T>(s) }
}

function closure_captures_type_arg_name() -> string {
    own f = make_decoder<UserSimple>();
    own u: UserSimple = f("{\"name\":\"Ada\"}");
    u.name
}

test "closure_captures_type_arg" {
    assert.equal(closure_captures_type_arg_name(), "Ada")
}

// ─── Enum round-trip ──────────────────────────────────────────────────────────

enum Color { Red Blue }

test "enum_variant_to_string" {
    assert.equal(baml.json.stringify(Color.Red), "\"Red\"")
}

function enum_variant_from_string_name() -> string {
    own c: Color = baml.json.decode<Color>("\"Blue\"");
    match (c) {
        Color.Blue => "Blue"
        _ => "other"
    }
}

test "enum_variant_from_string" {
    assert.equal(enum_variant_from_string_name(), "Blue")
}

// ─── Optional field round-trip ────────────────────────────────────────────────

class Profile { nickname: string? }

test "optional_field_present" {
    assert.equal(
        baml.json.stringify(Profile { nickname: "ada" }),
        "{\"nickname\":\"ada\"}",
    )
}

test "optional_field_null" {
    assert.equal(baml.json.stringify(Profile { nickname: null }), "{\"nickname\":null}")
}

function optional_field_decode_missing_is_null() -> bool {
    own p: Profile = baml.json.decode<Profile>("{}");
    p.nickname == null
}

test "optional_field_decode_missing" {
    assert.is_true(optional_field_decode_missing_is_null())
}

// ─── Recursive class round-trip ───────────────────────────────────────────────

class Tree { value: int  children: Tree[] }

function recursive_class_roundtrip_value() -> int {
    own t: Tree = Tree {
        value: 1,
        children: [
            Tree { value: 2, children: [] },
            Tree { value: 3, children: [Tree { value: 4, children: [] }] },
        ]
    };
    own s: string = baml.json.stringify(t);
    own d: Tree = baml.json.decode<Tree>(s);
    d.children[1].children[0].value
}

test "recursive_class_roundtrip" {
    assert.equal(recursive_class_roundtrip_value(), 4)
}

// ─── Error paths ──────────────────────────────────────────────────────────────

test "parse_throws_on_bad_json" {
    {
        own u: User = baml.json.decode<User>("{[");
        baml.sys.panic("expected from_string to throw")
    } catch (e) {
        baml.json.ParseError => null
    }
}

test "decode_throws_on_missing_field" {
    {
        own u: User = baml.json.decode<User>("{}");
        baml.sys.panic("expected from_string to throw")
    } catch (e) {
        baml.json.DecodeError => null
    }
}

test "serialize_throws_uint8array" {
    {
        own b: Bad = Bad { x: baml.Uint8Array.from_hex("00ff") };
        baml.json.stringify(b);
        baml.sys.panic("expected to_string to throw")
    } catch (e) {
        baml.json.SerializationError => null
    }
}

// A missing field's decode error names the class that lacks it in `path`, and
// the field in `message`.  The check is done inside a helper to avoid the
// test-block local-boxing bug when operating on a caught error via a local.

class Inner { value: int }
class Outer { inner: Inner }

function check_decode_error_path_contains_field() -> bool {
    {
        own u: Outer = baml.json.decode<Outer>("{\"inner\":{}}");
        false
    } catch (e) {
        own err: baml.json.DecodeError => {
            assert.equal(err.path, ".inner");
            assert.contains(err.message, "missing required field `value`");
            true
        }
    }
}

test "decode_error_path_points_at_missing_field" {
    assert.is_true(check_decode_error_path_contains_field())
}

// ─── Enum round-trip (combined) ──────────────────────────────────────────────

function enum_variant_roundtrip_eq() -> bool {
    own c: Color = Color.Blue;
    own s: string = baml.json.stringify(c);
    own d: Color = baml.json.decode<Color>(s);
    d == Color.Blue
}

test "enum_variant_roundtrip" {
    assert.is_true(enum_variant_roundtrip_eq())
}

// ─── Media field round-trip ──────────────────────────────────────────────────

class ProfileMedia { avatar: image }

test "media_field_to_string" {
    assert.equal(
        baml.json.stringify(ProfileMedia { avatar: image.from_url("https://example.com/a.png", "image/png") }),
        "{\"avatar\":{\"kind\":\"image\",\"source\":\"url\",\"value\":\"https://example.com/a.png\",\"mime\":\"image/png\"}}",
    )
}

function media_field_roundtrip_str() -> string {
    own p: ProfileMedia = ProfileMedia { avatar: image.from_url("https://example.com/a.png", "image/png") };
    own s: string = baml.json.stringify(p);
    own d: ProfileMedia = baml.json.decode<ProfileMedia>(s);
    baml.json.stringify(d)
}

test "media_field_roundtrip" {
    assert.equal(
        media_field_roundtrip_str(),
        "{\"avatar\":{\"kind\":\"image\",\"source\":\"url\",\"value\":\"https://example.com/a.png\",\"mime\":\"image/png\"}}",
    )
}

// ─── Field-level attributes ──────────────────────────────────────────────────

class ProfileAlias { @sap.Alias(name = "displayName") display_name: string }

test "alias_field_uses_raw_name_in_json" {
    assert.equal(
        baml.json.stringify(ProfileAlias { display_name: "Ada" }),
        "{\"display_name\":\"Ada\"}",
    )
}

function alias_field_decodes_raw_name_val() -> string {
    own d: ProfileAlias = baml.json.decode<ProfileAlias>("{\"display_name\":\"Ada\"}");
    d.display_name
}

test "alias_field_decodes_raw_name" {
    assert.equal(alias_field_decodes_raw_name_val(), "Ada")
}

class ProfileSkip {
    name: string
    @sap.Skip
    internal_id: string
}

class Bad { x: uint8array }

test "skip_field_still_emitted_in_json" {
    assert.equal(
        baml.json.stringify(ProfileSkip { name: "Ada", internal_id: "secret" }),
        "{\"name\":\"Ada\",\"internal_id\":\"secret\"}",
    )
}

// ─── json passthrough via TypeAlias ──────────────────────────────────────────

function from_string_json_passthrough_int_match() -> bool {
    own j: json = baml.json.decode<json>("42");
    match (j) {
        borrow n: int => true
        _ => false
    }
}

test "from_string_json_passthrough_int" {
    assert.is_true(from_string_json_passthrough_int_match())
}

function from_string_json_passthrough_numeric_string_match() -> bool {
    own j: json = baml.json.decode<json>("\"42\"");
    match (j) {
        borrow s: string => s == "42"
        _ => false
    }
}

test "from_string_json_passthrough_numeric_string" {
    assert.is_true(from_string_json_passthrough_numeric_string_match())
}

function from_string_json_passthrough_object_len() -> int {
    own j: json = baml.json.decode<json>("{\"x\":7}");
    match (j) {
        borrow m: map<string, json> => m.length()
        _ => -1
    }
}

test "from_string_json_passthrough_object" {
    assert.equal(from_string_json_passthrough_object_len(), 1)
}

function to_string_json_passthrough_str() -> string {
    own j: json = baml.json.parse("[1,2,3]");
    baml.json.stringify(j)
}

test "to_string_json_passthrough" {
    assert.equal(to_string_json_passthrough_str(), "[1,2,3]")
}
